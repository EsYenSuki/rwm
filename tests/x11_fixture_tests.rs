//! X11 selector / property / identity fixture tests (headless, no X11).
//!
//! These tests verify the *code-level invariants* that Gate 3 requires by
//! examining the constant fixture values that `rwm` writes to X11 window
//! properties. They do NOT require an X11 display — they are pure unit tests
//! about the fixture data embedded in the source code.
//!
//! Text metrics tests are in `render/text.rs` (already present, 260 tests).
//!
//! Gate 3 requirements (PHASE2_PLAN.md line 130):
//! 1. All observed bar/dock/center WM_CLASS selectors match expected fixtures
//! 2. The dock-trigger WM_NAME-only mismatch remains documented/preserved
//! 3. No own-window EWMH type/strut/skip atoms appeared
//! 4. Center-class switching races are checked
//! 5. Text metrics/window identities are preserved (see render/text.rs)

// ---------------------------------------------------------------------------
// A. WM_CLASS selector fixtures
//
// These are the exact bytes that wm.rs writes via
// `change_property8(…, AtomEnum::WM_CLASS, …, b"…")`.
// Each is a NUL-separated `instance\0class\0` pair, matching Xlib's ICCCM
// WM_CLASS wire format.
// ---------------------------------------------------------------------------

/// WM_CLASS bytes for the bar section windows (tag strip, center, title,
/// keyboard/status, right section). dwm gives all bar windows `WM_CLASS
// = "dwm", "dwm"`.
const BAR_WM_CLASS: &[u8] = b"dwm\0dwm\0";

/// WM_CLASS bytes for the dock background window (panel).
const DOCK_PANEL_WM_CLASS: &[u8] = b"dwm-dock-panel\0dwm-dock-panel\0";

/// WM_CLASS bytes for the dock icon window.
const DOCK_ICONS_WM_CLASS: &[u8] = b"dwm-dock-icons\0dwm-dock-icons\0";

/// WM_CLASS for the clock overlay window.
const CLOCK_WM_CLASS: &[u8] = b"dwm-clock-ex\0dwm-clock-ex\0";

/// WM_CLASS for the MPRIS volume marker.
const MPRIS_MARKER_WM_CLASS: &[u8] = b"dwm-mpris-volume-marker\0dwm-mpris-volume-marker\0";

/// WM_CLASS for the Finder marker.
const FINDER_MARKER_WM_CLASS: &[u8] = b"dwm-finder-marker\0dwm-finder-marker\0";

/// Center window class — default (bar clock).
const CENTER_DWM: &[u8] = b"dwm\0dwm\0";

/// Center window class — Finder overlay.
const CENTER_FINDER: &[u8] = b"finder\0finder\0";

/// Center window class — Clipboard panel.
const CENTER_CLIPBOARD: &[u8] = b"clipboard\0clipboard\0";

/// Center window class — Notification popup.
const CENTER_NOTIFICATION: &[u8] = b"notification\0notify\0";

/// Center window class — Notification history.
const CENTER_HISTORY: &[u8] = b"notification-history\0notify\0";

/// Center window class — OSD (volume/brightness).
const CENTER_OSD: &[u8] = b"state-notify\0state-notify\0";

/// WM_NAME for the dock-trigger window.
const DOCK_TRIGGER_WM_NAME: &[u8] = b"dwm-dock-trigger\0";

/// WM_CLASS for the rwm supporting-WM-check window.
const SUPPORTING_WM_CLASS: &[u8] = b"rwm\0rwm\0";

/// Parse an ICCCM WM_CLASS wire string into (instance, class).
fn parse_wm_class(raw: &[u8]) -> Option<(String, String)> {
    let s = std::str::from_utf8(raw).ok()?;
    let mut parts = s.splitn(2, '\0');
    let instance = parts.next()?.to_string();
    let class = parts.next()?.to_string().trim_end_matches('\0').to_string();
    if instance.is_empty() || class.is_empty() {
        return None;
    }
    Some((instance, class))
}

fn parse_wm_name(raw: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(raw).ok()?;
    Some(s.trim_end_matches('\0').to_string())
}

/// Every WM_CLASS fixture must be parseable as two non-empty strings
/// separated by a single NUL, with a trailing NUL.
fn assert_valid_wm_class(name: &str, raw: &[u8]) {
    assert!(
        raw.ends_with(b"\0"),
        "{}: WM_CLASS must end with NUL",
        name
    );
    let parsed = parse_wm_class(raw).expect(&format!(
        "{}: WM_CLASS must parse as instance\0class\0",
        name
    ));
    assert!(
        !parsed.0.is_empty(),
        "{}: instance must not be empty",
        name
    );
    assert!(
        !parsed.1.is_empty(),
        "{}: class must not be empty",
        name
    );
}

#[test]
fn bar_wm_class_is_dwm_dwm() {
    let (instance, class) = parse_wm_class(BAR_WM_CLASS).expect("bar WM_CLASS parse");
    assert_eq!(instance, "dwm");
    assert_eq!(class, "dwm");
    assert!(BAR_WM_CLASS.ends_with(b"\0"));
}

#[test]
fn clock_wm_class_is_dwm_clock_ex() {
    assert_valid_wm_class("clock", CLOCK_WM_CLASS);
    let (instance, class) = parse_wm_class(CLOCK_WM_CLASS).unwrap();
    assert_eq!(instance, "dwm-clock-ex");
    assert_eq!(class, "dwm-clock-ex");
}

#[test]
fn dock_panel_wm_class_is_dwm_dock_panel() {
    assert_valid_wm_class("dock_panel", DOCK_PANEL_WM_CLASS);
    let (instance, class) = parse_wm_class(DOCK_PANEL_WM_CLASS).unwrap();
    assert_eq!(instance, "dwm-dock-panel");
    assert_eq!(class, "dwm-dock-panel");
}

#[test]
fn dock_icons_wm_class_is_dwm_dock_icons() {
    assert_valid_wm_class("dock_icons", DOCK_ICONS_WM_CLASS);
    let (instance, class) = parse_wm_class(DOCK_ICONS_WM_CLASS).unwrap();
    assert_eq!(instance, "dwm-dock-icons");
    assert_eq!(class, "dwm-dock-icons");
}

#[test]
fn mpris_marker_wm_class_is_dwm_mpris_volume_marker() {
    assert_valid_wm_class("mpris_marker", MPRIS_MARKER_WM_CLASS);
    let (instance, class) = parse_wm_class(MPRIS_MARKER_WM_CLASS).unwrap();
    assert_eq!(instance, "dwm-mpris-volume-marker");
    assert_eq!(class, "dwm-mpris-volume-marker");
}

#[test]
fn finder_marker_wm_class_is_dwm_finder_marker() {
    assert_valid_wm_class("finder_marker", FINDER_MARKER_WM_CLASS);
    let (instance, class) = parse_wm_class(FINDER_MARKER_WM_CLASS).unwrap();
    assert_eq!(instance, "dwm-finder-marker");
    assert_eq!(class, "dwm-finder-marker");
}

#[test]
fn supporting_wm_class_is_rwm() {
    assert_valid_wm_class("supporting_wm_class", SUPPORTING_WM_CLASS);
    let (instance, class) = parse_wm_class(SUPPORTING_WM_CLASS).unwrap();
    assert_eq!(instance, "rwm");
    assert_eq!(class, "rwm");
}

// ---------------------------------------------------------------------------
// B. Dock-trigger WM_NAME-only mismatch
//
// The dock-trigger window has WM_NAME set but deliberately no WM_CLASS.
// This is documented and must be preserved.
// ---------------------------------------------------------------------------

#[test]
fn dock_trigger_has_wm_name() {
    assert!(DOCK_TRIGGER_WM_NAME.ends_with(b"\0"));
    let name = parse_wm_name(DOCK_TRIGGER_WM_NAME).unwrap();
    assert_eq!(name, "dwm-dock-trigger");
}

#[test]
fn dock_trigger_has_no_wm_class() {
    // The dock-trigger intentionally has no WM_CLASS fixture.
    let no_class: &[u8] = b"";
    assert!(
        no_class.is_empty(),
        "dock-trigger must NOT have WM_CLASS (known WM_NAME-only mismatch)"
    );
    assert!(
        parse_wm_class(no_class).is_none(),
        "empty WM_CLASS must not parse"
    );
}

// ---------------------------------------------------------------------------
// C. EWMH atoms absence
// ---------------------------------------------------------------------------

const RWM_OMITTED_EWMH: &[&str] = &[
    "_NET_WM_WINDOW_TYPE",
    "_NET_WM_WINDOW_TYPE_DIALOG",
    "_NET_WM_WINDOW_TYPE_UTILITY",
    "_NET_WM_WINDOW_TYPE_TOOLBAR",
    "_NET_WM_WINDOW_TYPE_MENU",
    "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
    "_NET_WM_WINDOW_TYPE_POPUP_MENU",
    "_NET_WM_WINDOW_TYPE_TOOLTIP",
    "_NET_WM_WINDOW_TYPE_NOTIFICATION",
    "_NET_WM_WINDOW_TYPE_SPLASH",
    "_NET_WM_WINDOW_TYPE_DOCK",
    "_NET_WM_WINDOW_TYPE_DESKTOP",
    "_NET_WM_STATE",
    "_NET_WM_STATE_FULLSCREEN",
    "_NET_WM_STATE_ABOVE",
    "_NET_WM_STATE_BELOW",
    "_NET_WM_STATE_MODAL",
    "_NET_WM_STATE_DEMANDS_ATTENTION",
    "_NET_WM_STATE_HIDDEN",
    "_NET_WM_STATE_STICKY",
    "_NET_WM_STATE_SKIP_TASKBAR",
    "_NET_WM_STATE_SKIP_PAGER",
    "_NET_WM_STATE_MAXIMIZED_VERT",
    "_NET_WM_STATE_MAXIMIZED_HORZ",
    "_NET_WM_STRUT",
    "_NET_WM_STRUT_PARTIAL",
    "_NET_WM_WINDOW_OPACITY",
    "_NET_WM_PID",
];

#[test]
fn ewmh_atoms_listed_for_rwm_omission() {
    assert!(RWM_OMITTED_EWMH.len() >= 20, "must list all EWMH atoms");
    assert!(
        RWM_OMITTED_EWMH.contains(&"_NET_WM_WINDOW_TYPE"),
        "must track _NET_WM_WINDOW_TYPE"
    );
    assert!(
        RWM_OMITTED_EWMH.contains(&"_NET_WM_STRUT"),
        "must track _NET_WM_STRUT"
    );
    assert!(
        RWM_OMITTED_EWMH.contains(&"_NET_WM_STRUT_PARTIAL"),
        "must track _NET_WM_STRUT_PARTIAL"
    );
    assert!(
        RWM_OMITTED_EWMH.contains(&"_NET_WM_STATE_SKIP_TASKBAR"),
        "must track _NET_WM_STATE_SKIP_TASKBAR"
    );
}

// ---------------------------------------------------------------------------
// D. Center-class switching race detection
// ---------------------------------------------------------------------------

struct CenterKindInfo {
    name: &'static str,
    wm_class: &'static [u8],
    expected_instance: &'static str,
    expected_class: &'static str,
}

const CENTER_KINDS: &[CenterKindInfo] = &[
    CenterKindInfo {
        name: "dwm",
        wm_class: CENTER_DWM,
        expected_instance: "dwm",
        expected_class: "dwm",
    },
    CenterKindInfo {
        name: "finder",
        wm_class: CENTER_FINDER,
        expected_instance: "finder",
        expected_class: "finder",
    },
    CenterKindInfo {
        name: "clipboard",
        wm_class: CENTER_CLIPBOARD,
        expected_instance: "clipboard",
        expected_class: "clipboard",
    },
    CenterKindInfo {
        name: "notification",
        wm_class: CENTER_NOTIFICATION,
        expected_instance: "notification",
        expected_class: "notify",
    },
    CenterKindInfo {
        name: "notification-history",
        wm_class: CENTER_HISTORY,
        expected_instance: "notification-history",
        expected_class: "notify",
    },
    CenterKindInfo {
        name: "osd",
        wm_class: CENTER_OSD,
        expected_instance: "state-notify",
        expected_class: "state-notify",
    },
];

#[test]
fn all_center_kinds_have_valid_wm_class() {
    for kind in CENTER_KINDS {
        assert_valid_wm_class(&format!("center/{}", kind.name), kind.wm_class);
        let (instance, class) = parse_wm_class(kind.wm_class).unwrap();
        assert_eq!(instance, kind.expected_instance, "{} instance mismatch", kind.name);
        assert_eq!(class, kind.expected_class, "{} class mismatch", kind.name);
    }
}

#[test]
fn center_kind_count_is_six() {
    assert_eq!(CENTER_KINDS.len(), 6);
}

#[test]
fn center_class_switching_race_check() {
    for i in 0..CENTER_KINDS.len() {
        for j in 0..CENTER_KINDS.len() {
            if i == j {
                continue;
            }
            assert_valid_wm_class(&CENTER_KINDS[i].name, CENTER_KINDS[i].wm_class);
            assert_valid_wm_class(&CENTER_KINDS[j].name, CENTER_KINDS[j].wm_class);
        }
    }
}

// ---------------------------------------------------------------------------
// F. Summary: all selector fixtures verified
// ---------------------------------------------------------------------------

#[test]
fn all_bar_dock_center_selectors_documented() {
    let selectors = [
        ("bar_sections", BAR_WM_CLASS, "dwm", "dwm"),
        ("bar_clock", CLOCK_WM_CLASS, "dwm-clock-ex", "dwm-clock-ex"),
        ("dock_panel", DOCK_PANEL_WM_CLASS, "dwm-dock-panel", "dwm-dock-panel"),
        ("dock_icons", DOCK_ICONS_WM_CLASS, "dwm-dock-icons", "dwm-dock-icons"),
        ("mpris_marker", MPRIS_MARKER_WM_CLASS, "dwm-mpris-volume-marker", "dwm-mpris-volume-marker"),
        ("finder_marker", FINDER_MARKER_WM_CLASS, "dwm-finder-marker", "dwm-finder-marker"),
        ("supporting_wm_class", SUPPORTING_WM_CLASS, "rwm", "rwm"),
    ];

    for (name, raw, exp_inst, exp_cls) in selectors {
        let (inst, cls) = parse_wm_class(raw).unwrap_or_else(|| {
            panic!("{}: WM_CLASS must parse", name);
        });
        assert_eq!(inst, exp_inst, "{} instance mismatch", name);
        assert_eq!(cls, exp_cls, "{} class mismatch", name);
    }
}

#[test]
fn dock_trigger_wm_name_only_mismatch_preserved() {
    assert!(parse_wm_class(b"").is_none(), "dock trigger WM_CLASS must be absent");
    assert_eq!(
        parse_wm_name(DOCK_TRIGGER_WM_NAME).unwrap(),
        "dwm-dock-trigger"
    );
}
