//! X11 fixture integration test binary.
//!
//! Connects to an X11 display (Xvfb), creates synthetic windows, sets
//! WM_CLASS / WM_NAME properties, reads them back, and verifies that the
//! wire protocol round-trips correctly.
//!
//! Requires an X11 display (Xvfb). Run under `DISPLAY=:99 Xvfb :99 ...`.

use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, BackingStore, ConnectionExt as XprotoConnExt, CreateWindowAux,
    PropMode, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// A fixture test result.
struct FixtureResult {
    name: &'static str,
    pass: bool,
    detail: String,
}

impl FixtureResult {
    fn pass(name: &'static str) -> Self {
        Self {
            name,
            pass: true,
            detail: String::new(),
        }
    }
    fn fail(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            pass: false,
            detail: detail.into(),
        }
    }
}

/// Connect to the X11 display :99. Falls back to :0 if :99 fails.
fn connect() -> Result<(RustConnection, usize)> {
    // Try :99 first (Xvfb), then fall back to default
    let conn_result = RustConnection::connect(Some(":99"));
    match conn_result {
        Ok((conn, screen_num)) => {
            Ok((conn, screen_num))
        }
        Err(e) => {
            eprintln!("Warning: could not connect to :99, falling back: {}", e);
            Ok(RustConnection::connect(None)?)
        }
    }
}

/// Create a simple override-redirect window under root.
fn create_test_window(conn: &RustConnection, screen_num: usize, w: u16, h: u16) -> Result<u32> {
    let win = conn.generate_id()?;
    let setup = conn.setup();
    let screen = &setup.roots[screen_num];
    x11rb::protocol::xproto::create_window(
        conn,
        screen.root_depth,
        win,
        screen.root,
        0,
        0,
        w,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new()
            .override_redirect(1)
            .backing_store(BackingStore::NOT_USEFUL),
    )?
    .check()?;
    Ok(win)
}

/// Create an InputOnly window (dock trigger style).
fn create_input_only_window(conn: &RustConnection, screen_num: usize, root: u32) -> Result<u32> {
    let win = conn.generate_id()?;
    let setup = conn.setup();
    let screen = &setup.roots[screen_num];
    x11rb::protocol::xproto::create_window(
        conn,
        0,
        win,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        screen.root_visual,
        &CreateWindowAux::new()
            .override_redirect(1)
            .event_mask(
                x11rb::protocol::xproto::EventMask::ENTER_WINDOW
                    | x11rb::protocol::xproto::EventMask::LEAVE_WINDOW,
            ),
    )?
    .check()?;
    Ok(win)
}

/// Set WM_CLASS on a window using change_property8 (raw bytes).
fn set_wm_class(conn: &RustConnection, win: u32, instance: &str, class: &str) -> Result<()> {
    let raw: &[u8] = &format!("{}\0{}\0", instance, class).into_bytes();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, raw)?
        .check()?;
    Ok(())
}

/// Set WM_NAME on a window using change_property8 (raw bytes).
fn set_wm_name(conn: &RustConnection, win: u32, name: &str) -> Result<()> {
    let raw: &[u8] = &format!("{}\0", name).into_bytes();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, raw)?
        .check()?;
    Ok(())
}

/// Read WM_CLASS back from a window.
fn get_wm_class(conn: &RustConnection, win: u32) -> Result<Option<String>> {
    let reply = conn.get_property(false, win, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)?
        .reply()?;
    if reply.value.is_empty() {
        return Ok(None);
    }
    let s = std::str::from_utf8(&reply.value).ok();
    Ok(s.map(|s| s.to_string()))
}

/// Read WM_NAME back from a window.
fn get_wm_name(conn: &RustConnection, win: u32) -> Result<Option<String>> {
    let reply = conn.get_property(false, win, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 256)?
        .reply()?;
    if reply.value.is_empty() {
        return Ok(None);
    }
    let s = std::str::from_utf8(&reply.value).ok();
    Ok(s.map(|s| s.trim_end_matches('\0').to_string()))
}

/// Read an atom property — returns "present" if the property exists.
fn get_atom_property(conn: &RustConnection, win: u32, atom_name: &str) -> Result<String> {
    let cookie = conn.intern_atom(false, atom_name.as_bytes())?;
    let atom = match cookie.reply() {
        Ok(a) => a.atom,
        Err(_) => return Ok(String::new()),
    };
    let reply = conn.get_property(false, win, atom, AtomEnum::ATOM, 0, 64)?
        .reply()?;
    if reply.value.is_empty() {
        return Ok(String::new());
    }
    Ok("present".to_string())
}

/// Map the window and flush.
fn map_window(conn: &RustConnection, win: u32) -> Result<()> {
    conn.map_window(win)?.check()?;
    std::thread::sleep(Duration::from_millis(10));
    Ok(())
}

fn main() -> Result<()> {
    println!("=== X11 Fixture Integration Test ===");
    println!("Connecting to X11 display...");

    let (conn, screen_num) = match connect() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("FATAL: Cannot connect to X11 display: {}", e);
            eprintln!("Make sure Xvfb is running and DISPLAY is set.");
            eprintln!("Usage: Xvfb :99 -screen 0 1280x720x24 &");
            eprintln!("       DISPLAY=:99 ./target/debug/x11_fixture");
            std::process::exit(1);
        }
    };

    let setup = conn.setup();
    let screen = &setup.roots[screen_num];
    let root = screen.root;
    println!(
        "Connected to display :{}  (root=0x{:x}, screen_depth={})",
        screen_num, root, screen.root_depth
    );

    let mut results: Vec<FixtureResult> = Vec::new();

    // ======================================================================
    // Test 1: WM_CLASS round-trip for bar window ("dwm\0dwm\0")
    // ======================================================================
    {
        let win = create_test_window(&conn, screen_num, 100, 30)?;
        map_window(&conn, win)?;

        set_wm_class(&conn, win, "dwm", "dwm")?;

        let got = get_wm_class(&conn, win)?.unwrap_or_default();
        // X11 wire format for WM_CLASS is instance\0class\0
        let expected = "dwm\0dwm\0";
        let pass = got == expected;
        results.push(if pass {
            FixtureResult::pass("wm_class_bar_roundtrip")
        } else {
            FixtureResult::fail(
                "wm_class_bar_roundtrip",
                format!("expected '{}' got '{}'", expected, got),
            )
        });
        println!("Test wm_class_bar_roundtrip: {}", if pass { "PASS" } else { "FAIL" });

        conn.destroy_window(win)?;
    }

    // ======================================================================
    // Test 2: WM_CLASS absent on dock-trigger (WM_NAME only)
    // ======================================================================
    {
        let win = create_test_window(&conn, screen_num, 1, 1)?;
        map_window(&conn, win)?;

        set_wm_name(&conn, win, "dwm-dock-trigger")?;

        let got = get_wm_class(&conn, win)?;
        let pass = got.is_none();
        results.push(if pass {
            FixtureResult::pass("dock_trigger_no_wm_class")
        } else {
            FixtureResult::fail(
                "dock_trigger_no_wm_class",
                format!("got WM_CLASS: {:?}", got),
            )
        });
        println!("Test dock_trigger_no_wm_class: {}", if pass { "PASS" } else { "FAIL" });

        conn.destroy_window(win)?;
    }

    // ======================================================================
    // Test 3: Dock-trigger WM_NAME property
    // ======================================================================
    {
        let win = create_test_window(&conn, screen_num, 1, 1)?;
        map_window(&conn, win)?;

        set_wm_name(&conn, win, "dwm-dock-trigger")?;

        let name = get_wm_name(&conn, win)?;
        let pass = name.is_some() && name.as_deref() == Some("dwm-dock-trigger");
        results.push(if pass {
            FixtureResult::pass("dock_trigger_wm_name")
        } else {
            FixtureResult::fail(
                "dock_trigger_wm_name",
                format!("expected 'dwm-dock-trigger' got {:?}", name),
            )
        });
        println!("Test dock_trigger_wm_name: {}", if pass { "PASS" } else { "FAIL" });

        conn.destroy_window(win)?;
    }

    // ======================================================================
    // Test 4: Bar section WM_CLASS = "dwm" / "dwm" on all bar sections
    // ======================================================================
    {
        let mut all_pass = true;
        for section_name in &["tag_strip", "center", "title", "keyboard", "right"] {
            let win = create_test_window(&conn, screen_num, 50, 30)?;
            map_window(&conn, win)?;

            set_wm_class(&conn, win, "dwm", "dwm")?;
            let got = get_wm_class(&conn, win)?.unwrap_or_default();
            if got != "dwm\0dwm\0" {
                all_pass = false;
                eprintln!("  section {} WM_CLASS mismatch", section_name);
            }
            conn.destroy_window(win)?;
        }
        results.push(if all_pass {
            FixtureResult::pass("bar_sections_wm_class")
        } else {
            FixtureResult::fail(
                "bar_sections_wm_class",
                "one or more bar sections had wrong WM_CLASS",
            )
        });
        println!("Test bar_sections_wm_class: {}", if all_pass { "PASS" } else { "FAIL" });
    }

    // ======================================================================
    // Test 5: Center window class switching (simulated rapid changes)
    // ======================================================================
    {
        let win = create_test_window(&conn, screen_num, 200, 30)?;
        map_window(&conn, win)?;

        let classes = [
            ("dwm", "dwm"),
            ("finder", "finder"),
            ("clipboard", "clipboard"),
            ("notification", "notify"),
            ("notification-history", "notify"),
            ("state-notify", "state-notify"),
        ];

        let mut race_ok = true;
        for (i, (inst, cls)) in classes.iter().enumerate() {
            set_wm_class(&conn, win, inst, cls)?;
            let got = get_wm_class(&conn, win)?.unwrap_or_default();
            let expected = format!("{}\0{}\0", inst, cls);
            if got != expected {
                race_ok = false;
                eprintln!(
                    "  center switch {} failed: expected '{}' got '{}'",
                    i, expected, got
                );
            }
        }
        results.push(if race_ok {
            FixtureResult::pass("center_class_switching_race")
        } else {
            FixtureResult::fail(
                "center_class_switching_race",
                "one or more center class switches produced garbage",
            )
        });
        println!("Test center_class_switching_race: {}", if race_ok { "PASS" } else { "FAIL" });

        conn.destroy_window(win)?;
    }

    // ======================================================================
    // Test 6: EWMH atoms absent on rwm-owned windows
    // ======================================================================
    {
        let win = create_test_window(&conn, screen_num, 100, 30)?;
        map_window(&conn, win)?;
        set_wm_class(&conn, win, "dwm", "dwm")?;

        let ewmh_atoms = [
            "_NET_WM_WINDOW_TYPE",
            "_NET_WM_STRUT",
            "_NET_WM_STRUT_PARTIAL",
            "_NET_WM_STATE_SKIP_TASKBAR",
        ];

        let mut all_absent = true;
        for atom_name in &ewmh_atoms {
            let result = get_atom_property(&conn, win, atom_name);
            if let Ok(val) = result {
                if !val.is_empty() {
                    all_absent = false;
                    eprintln!("  {} found on bar window (unexpected)", atom_name);
                }
            }
        }
        results.push(if all_absent {
            FixtureResult::pass("ewmh_atoms_absent_on_bar")
        } else {
            FixtureResult::fail(
                "ewmh_atoms_absent_on_bar",
                "EWMH atoms present on bar window",
            )
        });
        println!("Test ewmh_atoms_absent_on_bar: {}", if all_absent { "PASS" } else { "FAIL" });

        conn.destroy_window(win)?;
    }

    // ======================================================================
    // Test 7: Dock panel and icon windows WM_CLASS
    // ======================================================================
    {
        let bg_win = create_test_window(&conn, screen_num, 200, 50)?;
        let icon_win = create_test_window(&conn, screen_num, 200, 50)?;
        map_window(&conn, bg_win)?;
        map_window(&conn, icon_win)?;

        set_wm_class(&conn, bg_win, "dwm-dock-panel", "dwm-dock-panel")?;
        set_wm_class(&conn, icon_win, "dwm-dock-icons", "dwm-dock-icons")?;

        let bg_got = get_wm_class(&conn, bg_win)?.unwrap_or_default();
        let icon_got = get_wm_class(&conn, icon_win)?.unwrap_or_default();

        let pass = bg_got == "dwm-dock-panel\0dwm-dock-panel\0"
            && icon_got == "dwm-dock-icons\0dwm-dock-icons\0";

        results.push(if pass {
            FixtureResult::pass("dock_wm_class")
        } else {
            FixtureResult::fail(
                "dock_wm_class",
                format!("bg='{}' icon='{}'", bg_got, icon_got),
            )
        });
        println!("Test dock_wm_class: {}", if pass { "PASS" } else { "FAIL" });

        conn.destroy_window(bg_win)?;
        conn.destroy_window(icon_win)?;
    }

    // ======================================================================
    // Test 8: Clock overlay window WM_CLASS + WM_NAME
    // ======================================================================
    {
        let win = create_test_window(&conn, screen_num, 80, 30)?;
        map_window(&conn, win)?;

        set_wm_class(&conn, win, "dwm-clock-ex", "dwm-clock-ex")?;
        set_wm_name(&conn, win, "dwm-clock-ex")?;

        let class_got = get_wm_class(&conn, win)?.unwrap_or_default();
        let name_got = get_wm_name(&conn, win)?.unwrap_or_default();

        let pass = class_got == "dwm-clock-ex\0dwm-clock-ex\0"
            && name_got == "dwm-clock-ex";

        results.push(if pass {
            FixtureResult::pass("clock_wm_class_and_name")
        } else {
            FixtureResult::fail(
                "clock_wm_class_and_name",
                format!("class='{}' name='{}'", class_got, name_got),
            )
        });
        println!("Test clock_wm_class_and_name: {}", if pass { "PASS" } else { "FAIL" });

        conn.destroy_window(win)?;
    }

    // ======================================================================
    // Test 9: RWM supporting WM check window
    // ======================================================================
    {
        let win = create_test_window(&conn, screen_num, 1, 1)?;
        map_window(&conn, win)?;

        set_wm_class(&conn, win, "rwm", "rwm")?;
        let got = get_wm_class(&conn, win)?.unwrap_or_default();
        let pass = got == "rwm\0rwm\0";

        results.push(if pass {
            FixtureResult::pass("supporting_wm_class_rwm")
        } else {
            FixtureResult::fail(
                "supporting_wm_class_rwm",
                format!("expected 'rwm\\0rwm' got '{}'", got),
            )
        });
        println!("Test supporting_wm_class_rwm: {}", if pass { "PASS" } else { "FAIL" });

        conn.destroy_window(win)?;
    }

    // ======================================================================
    // Test 10: Input-only dock-trigger window (no WM_CLASS, WM_NAME only)
    // ======================================================================
    {
        let win = create_input_only_window(&conn, screen_num, root)?;

        set_wm_name(&conn, win, "dwm-dock-trigger")?;

        let wm_class = get_wm_class(&conn, win)?;
        let name = get_wm_name(&conn, win)?.unwrap_or_default();

        let pass = wm_class.is_none() && name == "dwm-dock-trigger";

        results.push(if pass {
            FixtureResult::pass("input_only_dock_trigger")
        } else {
            FixtureResult::fail(
                "input_only_dock_trigger",
                format!(
                    "wm_class={:?} name='{}' (expected None, 'dwm-dock-trigger')",
                    wm_class, name
                ),
            )
        });
        println!("Test input_only_dock_trigger: {}", if pass { "PASS" } else { "FAIL" });

        conn.destroy_window(win)?;
    }

    // ======================================================================
    // Summary
    // ======================================================================
    println!("\n=== Summary ===");
    let passed = results.iter().filter(|r| r.pass).count();
    let failed = results.iter().filter(|r| !r.pass).count();
    for r in &results {
        let status = if r.pass { "PASS" } else { "FAIL" };
        print!("  [{}] {} ", status, r.name);
        if !r.pass {
            println!(" — {}", r.detail);
        } else {
            println!();
        }
    }
    println!(
        "Total: {} passed, {} failed, {} total",
        passed,
        failed,
        results.len()
    );

    if failed == 0 {
        println!("All fixture tests PASSED.");
        std::process::exit(0);
    } else {
        eprintln!("{} fixture tests FAILED.", failed);
        std::process::exit(1);
    }
}
