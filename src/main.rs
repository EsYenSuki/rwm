// X11 keysym constants keep the C header's XK_* mixed-case names.
#![allow(non_upper_case_globals)]

mod bar;
mod clipboard;
mod clock;
mod config;
mod core;
mod dim;
mod dock;
mod drw;
mod egl;
mod vk;
mod vk_render;
mod finder;
mod finder_math;
mod finder_net;
mod finder_search;
mod fontconfig;
mod gl;
mod gl_api;
mod icon;
mod keys;
mod mpris;
mod notification;
mod platform;
mod render;
mod simd;
mod sound;
mod status;
mod text;
mod tray;
mod tree;
mod ui;
mod wm;
mod rwm_bridge;
mod services;

use std::env;
use std::error::Error;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use x11rb::connection::Connection;
use x11rb::protocol::randr;
use x11rb::protocol::xproto::Window;
use x11rb::rust_connection::RustConnection;

use tree::Rect;
use wm::Wm;

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

/// `kill rwm` (SIGTERM), Ctrl-C, or a hung-up terminal must unwind through
/// `Drop`: destroying the tray window also destroys every embedded icon, which
/// crashes apps like Discord when their GdkWindow disappears underneath them.
/// Signals do not run destructors, so flag the request and let the main loop
/// call `shutdown()` (via `Drop`) before exiting.
static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_shutdown_signal(_: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
}

fn monitor_rects(conn: &RustConnection, root: Window, screen: Rect) -> Result<Vec<Rect>> {
    let reply = randr::get_monitors(conn, root, true)?.reply()?;
    let mut rects: Vec<Rect> = reply
        .monitors
        .iter()
        .map(|m| {
            // Clamp RandR monitor rect to the actual screen geometry.
            // Xvfb RandR may report a larger mode (e.g. 1280x1024) than
            // the X server's configured screen (e.g. 1280x720).  Without
            // this clamp the workarea overflows the visible area.
            let sx = screen.x;
            let sy = screen.y;
            let sw = screen.w as i32;
            let sh = screen.h as i32;
            let mx = m.x as i32;
            let my = m.y as i32;
            let mw = m.width as i32;
            let mh = m.height as i32;
            // Intersection: max(start), min(end)
            let rx = mx.max(sx);
            let ry = my.max(sy);
            let re = (mx + mw).min(sx + sw);
            let be = (my + mh).min(sy + sh);
            Rect {
                x: rx,
                y: ry,
                w: (re - rx).max(0) as u32,
                h: (be - ry).max(0) as u32,
            }
        })
        .collect();
    if rects.is_empty() {
        rects.push(screen);
    }
    Ok(rects)
}

/// X11 event loop — existing behaviour, unchanged.
fn run_x11(cmds: &[String], vulkan: bool) -> Result {
    if vulkan {
        eprintln!("rwm: Vulkan backend requested (--vulkan), using zero-copy DRI3 DMA-BUF surface path");
    }
    for cmd in cmds {
        wm::spawn(cmd)?;
    }
    unsafe {
        x11::xlib::XInitThreads();
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::signal(
                sig,
                on_shutdown_signal as *const () as libc::sighandler_t,
            );
        }
    }
    let (conn, screen_num) = x11rb::connect(None)?;
    let (root, width, height, min_kc, max_kc) = {
        let setup = conn.setup();
        let s = &setup.roots[screen_num];
        (
            s.root,
            s.width_in_pixels,
            s.height_in_pixels,
            setup.min_keycode,
            setup.max_keycode,
        )
    };

    let screen = Rect {
        x: 0,
        y: 0,
        w: width as u32,
        h: height as u32,
    };
    let rects = monitor_rects(&conn, root, screen)?;
    let mut wm = Wm::new(conn, root, rects, min_kc, max_kc)?;
    finder::prewarm_icons();
    let mut next_refresh = wm.next_tick();

    loop {
        if SHUTDOWN_REQUESTED.load(Ordering::SeqCst) {
            break;
        }
        let mut event = wm.conn.poll_for_event()?;
        while let Some(ev) = event {
            let next = wm.conn.poll_for_event()?;
            let skip = matches!(
                (&ev, &next),
                (
                    x11rb::protocol::Event::MotionNotify(a),
                    Some(x11rb::protocol::Event::MotionNotify(b))
                ) if a.event == b.event
            );
            if !skip {
                wm.handle(ev)?;
            }
            event = next;
        }
        wm.sync_bar_suspended();
        if wm.restart {
            wm.shutdown();
            let exe = env::current_exe()?;
            let err = Command::new(exe).args(env::args().skip(1)).exec();
            return Err(err.into());
        }
        if wm.finder_active()
            || wm.clipboard_active()
            || wm.needs_refresh()
            || next_refresh.saturating_duration_since(Instant::now()).is_zero()
        {
            wm.refresh()?;
            next_refresh = wm.next_tick();
        }
        wm.conn.flush()?;
        wm.wait_event_with_touchpad(next_refresh.saturating_duration_since(Instant::now()))?;
        wm.present_ready_frames()?;
    }
    Ok(())
}

/// Validate Wayland-specific startup options that are not supported yet.
///
/// The compositor renderer is GLES in Phase 4; internal RWM bar/UI Vulkan is
/// pending, so `--vulkan` on Wayland must fail explicitly instead of silently
/// ignoring the flag or touching X11.
fn validate_wayland_startup(vulkan: bool, cmds: &[String]) -> std::result::Result<(), String> {
    if vulkan {
        return Err(
            "--vulkan is not supported on the Wayland backend yet: the hybrid UI \
             (GLES compositor with Vulkan bar/widgets) is not implemented; omit --vulkan"
                .into(),
        );
    }
    if let Some(cmd) = cmds.first() {
        return Err(format!(
            "Wayland backend cannot spawn startup command '{cmd}' yet"
        ));
    }
    Ok(())
}

#[cfg(feature = "wayland")]
fn run_wayland(cmds: &[String], vulkan: bool) -> Result {
    use platform::wayland::{WaylandPlatform, WaylandRuntime};

    validate_wayland_startup(vulkan, cmds)?;
    // Compositor scene is GLES-only in Phase 4; do not enable X11/bar Vulkan.
    crate::config::set_vulkan_backend(false);

    let platform = WaylandPlatform::new(None).map_err(|e| e.to_string())?;
    let socket_path = platform
        .socket_path()
        .map(std::path::Path::to_path_buf)
        .ok_or("Wayland display has no listening socket path")?;
    eprintln!(
        "rwm: Wayland compositor listening on {}",
        socket_path.display()
    );

    unsafe {
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::signal(
                sig,
                on_shutdown_signal as *const () as libc::sighandler_t,
            );
        }
    }

    let display = platform.into_display();
    let mut runtime = WaylandRuntime::new(display)?;
    runtime.run_until(|| SHUTDOWN_REQUESTED.load(Ordering::SeqCst))?;
    eprintln!("rwm: Wayland compositor shutting down");
    Ok(())
}

#[cfg(not(feature = "wayland"))]
fn run_wayland(_cmds: &[String], _vulkan: bool) -> Result {
    Err(
        "Wayland backend requested but the `wayland` feature is not enabled; \
         rebuild with `--features wayland` or use `--backend x11`"
            .into(),
    )
}

fn print_usage() {
    eprintln!("Usage: rwm [--backend x11|wayland] [--vulkan] [command ...]");
    eprintln!("  --backend x11|wayland  Select display backend (default: x11)");
    eprintln!("  --vulkan               Use Vulkan zero-copy (DRI3 DMA-BUF) rendering");
}

/// Parsed command line. `--vulkan` is orthogonal to `--backend`, so both are
/// accepted in any order and anything else is a startup command (X11 only).
#[derive(Debug, PartialEq, Eq)]
struct Cli {
    backend: platform::Backend,
    vulkan: bool,
    help: bool,
    cmds: Vec<String>,
}

fn parse_cli(args: &[String]) -> std::result::Result<Cli, String> {
    let (backend, remaining) = platform::parse_backend(args)?;
    let mut cli = Cli {
        backend,
        vulkan: false,
        help: false,
        cmds: Vec::new(),
    };
    for arg in remaining {
        match arg.as_str() {
            "--vulkan" => cli.vulkan = true,
            "--help" | "-h" => cli.help = true,
            _ => cli.cmds.push(arg),
        }
    }
    Ok(cli)
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    let cli = match parse_cli(&args) {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("rwm: {err}");
            std::process::exit(1);
        }
    };

    if cli.help {
        print_usage();
        return;
    }

    let result: Result = match cli.backend {
        platform::Backend::X11 => {
            crate::config::set_vulkan_backend(cli.vulkan);
            run_x11(&cli.cmds, cli.vulkan)
        }
        platform::Backend::Wayland => run_wayland(&cli.cmds, cli.vulkan),
    };

    if let Err(e) = result {
        eprintln!("rwm: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn vulkan_and_backend_are_order_independent() {
        let expected = Cli {
            backend: platform::Backend::Wayland,
            vulkan: true,
            help: false,
            cmds: Vec::new(),
        };
        for order in [
            args(&["--backend", "wayland", "--vulkan"]),
            args(&["--vulkan", "--backend", "wayland"]),
            args(&["--backend=wayland", "--vulkan"]),
            args(&["--vulkan", "--backend=wayland"]),
        ] {
            assert_eq!(parse_cli(&order).unwrap(), expected, "order {order:?}");
        }
    }

    #[test]
    fn x11_defaults_are_preserved_without_flags() {
        let cli = parse_cli(&args(&["xterm", "firefox"])).unwrap();
        assert_eq!(cli.backend, platform::Backend::X11);
        assert!(!cli.vulkan);
        assert_eq!(cli.cmds, args(&["xterm", "firefox"]));
    }

    #[test]
    fn x11_vulkan_keeps_commands_in_order() {
        let cli = parse_cli(&args(&["--vulkan", "xterm", "--backend", "x11", "app"])).unwrap();
        assert_eq!(cli.backend, platform::Backend::X11);
        assert!(cli.vulkan);
        assert_eq!(cli.cmds, args(&["xterm", "app"]));
    }

    #[test]
    fn invalid_backend_is_rejected_before_startup() {
        assert!(parse_cli(&args(&["--backend", "drm"])).is_err());
        assert!(parse_cli(&args(&["--vulkan", "--backend"])).is_err());
    }

    #[test]
    fn wayland_vulkan_is_explicitly_unsupported() {
        let err = validate_wayland_startup(true, &[]).unwrap_err();
        assert!(err.contains("--vulkan"), "unexpected error: {err}");
        assert!(err.contains("GLES"), "unexpected error: {err}");
        assert!(err.contains("hybrid UI"), "unexpected error: {err}");
    }

    #[test]
    fn wayland_startup_commands_are_explicitly_unsupported() {
        let cmds = vec!["xterm".to_string()];
        let err = validate_wayland_startup(false, &cmds).unwrap_err();
        assert!(err.contains("xterm"), "unexpected error: {err}");
    }

    #[test]
    fn wayland_default_startup_is_valid() {
        assert!(validate_wayland_startup(false, &[]).is_ok());
    }

    #[cfg(not(feature = "wayland"))]
    #[test]
    fn wayland_without_feature_is_explicit_error() {
        let err = run_wayland(&[], false)
            .expect_err("wayland feature is disabled")
            .to_string();
        assert!(err.contains("not enabled"), "unexpected error: {err}");
    }
}
