//! Layout settings, named after AnDWM's config.def.h. Edit and rebuild.

/// One pinned dock application. `desktop` names the file inside the usual
/// application directories; it supplies the launcher icon and command. The
/// window's `WM_CLASS` instance or class is matched case-insensitively against
/// `classes`, so a browser whose instance is `Navigator` still groups with its
/// `zen` class.
pub struct DockApp {
    pub desktop: &'static str,
    pub classes: &'static [&'static str],
    /// Optional command that replaces the desktop file's `Exec` line; the file
    /// still supplies the launcher icon. Leading `NAME=VALUE` tokens set the
    /// environment, e.g. `MOZ_X11_EGL=1 zen-browser` or `kitty -1`.
    pub command: Option<&'static str>,
    /// When true, the launcher is shown only while the app has no windows at
    /// all. Once a window exists, only its window icons appear, on the
    /// workspace(s) that own them, instead of a launcher everywhere else.
    pub launcher_only_when_closed: bool,
}

/// config.h `dockapps`: pinned applications, left to right. Each app
/// contributes its windows on the current workspace, or a launcher when it has
/// none there. `launcher_only_when_closed` apps skip that launcher while any of
/// their windows is open, so they follow the workspace that owns them.
pub const DOCK_APPS: &[DockApp] = &[
    DockApp {
        desktop: "zen.desktop",
        classes: &["zen", "navigator"],
        // Match the Super+B bind, so dock launches share its Mozilla env.
        command: Some("MOZ_X11_EGL=1 MOZ_USE_XINPUT2=1 zen-browser"),
        launcher_only_when_closed: false,
    },
    DockApp {
        desktop: "io.github.koimsurai.Arke.desktop",
        classes: &["io.github.koimsurai"],
        command: None,
        launcher_only_when_closed: false,
    },
    DockApp {
        desktop: "kitty.desktop",
        classes: &["kitty"],
        // `-1` starts a new instance instead of asking the kitty server.
        command: Some("kitty -1"),
        launcher_only_when_closed: false,
    },
    DockApp {
        // Debian's Phoenix package installs this desktop entry under its
        // executable name. The StartupWMClass remains com.discord.libdiscord.
        desktop: "discord-phoenix.desktop",
        classes: &[
            "com.discord.libdiscord",
            "discord-phoenix",
            "discord",
            "discord development",
            "discorddevelopment",
        ],
        command: None,
        // Discord is a normal pinned launcher while it is closed. Once it has
        // a window, the launcher disappears everywhere and only its window
        // icon remains, on the workspace that owns it.
        launcher_only_when_closed: true,
    },
];
/// Base icon side in pixels at rest.
pub const DOCK_ICON_SIZE: i32 = 44;
/// Icon side under the pointer.
pub const DOCK_ICON_MAX: i32 = 68;
/// Horizontal gap between resting icons.
pub const DOCK_ICON_GAP: i32 = 10;
/// Equal padding around the resting icons: above/below them in the
/// background, and left/right at the ends of the row.
pub const DOCK_PADDING: i32 = 12;
/// Gap below the pill, which is also the reveal trigger height.
pub const DOCK_BOTTOM_MARGIN: i32 = 12;
/// Extra pixels added to each side of the hover trigger strip, so the dock
/// reveals even when the pointer is a bit outside the resting icon row.
pub const DOCK_TRIGGER_EXTRA_W: i32 = 80;
/// Grace period after the pointer leaves the dock before it hides.
pub const DOCK_HIDE_DELAY_MS: u64 = 200;
/// Delay before a newly empty workspace pins the dock open. Switching to a
/// workspace with no windows waits a moment instead of popping the dock up in
/// the same frame as the switch.
pub const DOCK_EMPTY_SHOW_DELAY_MS: u64 = 400;
/// How long the dock stays visible after window-management events such as
/// workspace switches, window open/close, hide/restore, or moving a window.
pub const DOCK_REVEAL_MS: u64 = 1000;
/// Delay before a newly appeared dock icon starts rising. The bar has already
/// taken its new width during this pause, so the size change is seen first.
pub const DOCK_ENTER_DELAY_MS: u64 = 120;
/// Duration of the rise animation for a newly appeared dock icon.
pub const DOCK_ENTER_MS: u64 = 240;
/// Duration of the pill resize / neighbour-slide animation that opens a slot
/// for a newly appeared icon.
pub const DOCK_SLIDE_MS: u64 = 240;
/// Duration of the drop-out animation when a window's icon leaves the dock
/// (the app was closed or its window moved away).
pub const DOCK_EXIT_MS: u64 = 220;
/// Downward travel of an icon that is leaving the dock, in pixels.
pub const DOCK_EXIT_DROP: i32 = 28;
/// How often the pointer is sampled while it is in the larger trigger zone
/// beside/above the visible bar. That zone has no input window (so clicks fall
/// through to the client underneath), so the dock polls it instead.
pub const DOCK_GRACE_POLL_MS: u64 = 32;
/// Cursor distance over which icons reach their full size.
pub const DOCK_MAGNIFY_RADIUS: f32 = 110.0;
/// Duration of the eased ramp between rest and full magnification as the
/// pointer enters or leaves the dock.
pub const DOCK_MAGNIFY_MS: u64 = 160;
/// Pinned and window icons are decoded at this many pixels, then scaled down
/// to their drawn size with an XRender transform.
pub const DOCK_ICON_LOAD_SIZE: u32 = 96;
/// Background fill, 25% black in 32-bit ARGB. `argb_u32` premultiplies it, so
/// every background pixel is `(0x40, 0x00, 0x00, 0x00)` — a quarter-opaque
/// black wash over whatever the compositor samples behind the dock.
pub const DOCK_PANEL_COLOR: [u8; 4] = [0, 0, 0, 64];
#[allow(dead_code)]
pub const DOCK_PANEL_BORDER: [u8; 4] = [235, 235, 245, 40];
/// Diameter of the running-indicator dot drawn under each app icon.
pub const DOCK_DOT_SIZE: i32 = 5;
/// Color of the dot when the app is running but its window is not mapped on the
/// current workspace (iconified, or on another tag). A mapped window instead
/// gets a dot in the workspace (tag) indicator color.
pub const DOCK_DOT_IDLE: [u8; 4] = [0x6c, 0x70, 0x86, 0xff];
/// Scale applied to an icon while its mouse button is held down.
pub const DOCK_PRESS_SCALE: f32 = 0.82;
/// Opacity of an icon while its mouse button is held down.
pub const DOCK_PRESS_ALPHA: f32 = 0.55;
/// Duration of the press-down scale animation.
pub const DOCK_PRESS_DOWN_MS: u64 = 110;
/// Duration of the release (spring-back) scale animation.
pub const DOCK_PRESS_UP_MS: u64 = 180;
/// Upward travel of the launch "loading" bounce, in pixels. Also reserved as
/// headroom in the icon window so a magnified bouncing icon is not clipped.
pub const DOCK_LAUNCH_BOUNCE: i32 = 10;
/// Duration of the upward half of the launch bounce (ease-out).
pub const DOCK_LAUNCH_UP_MS: u64 = 320;
/// Duration of the downward half of the launch bounce (ease-in).
pub const DOCK_LAUNCH_DOWN_MS: u64 = 320;
/// Give up the launch bounce after this long even if no window appeared.
pub const DOCK_LAUNCH_TIMEOUT_MS: u64 = 10_000;

/// config.def.h `floatbar`: the bar floats inside the outer gap.
pub const FLOATBAR: bool = true;
/// Float windows whose `WM_NORMAL_HINTS` pin both axes to one size (min == max).
/// EWMH dialog types already float; this is the fallback for clients that
/// publish no window type but are unresizable, such as updater popups. No app
/// names are involved, so any client with the same hints gets the same rule.
pub const FLOAT_FIXED_SIZE: bool = true;
/// config.def.h `topbar`.
pub const TOPBAR: bool = true;
/// Keep menus and popups opened from a system-tray icon stacked above the bar.
/// Without this, raising the always-on-top bar layer buries the menu a tray
/// app just mapped, so its top rows are hidden behind the tray it came from.
pub const TRAY_MENUS_ABOVE_BAR: bool = true;
/// Attempt a 32-bit ARGB visual (with an XRender alpha mask) for the center
/// clock bar window, as dwm does for its finder popup. Set to `false` to force
/// the default root visual everywhere; the same fallback is used automatically
/// when the server has no ARGB visual or rejects its creation.
pub const FINDER_ARGB: bool = true;
/// Allow the EGL readback fallback when the driver accepts pixmap surfaces but
/// does not publish their pixels to XRender. `0` forces the zero-copy path so
/// EGL can be tested on its own; `1` restores the XImage upload fallback for
/// software drivers such as Mesa on Xvfb.
pub const EGL_FALLBACK: u8 = 0;

use std::sync::atomic::{AtomicBool, Ordering};

static USE_VULKAN: AtomicBool = AtomicBool::new(false);

pub fn set_vulkan_backend(enabled: bool) {
    USE_VULKAN.store(enabled, Ordering::Relaxed);
}

pub fn use_vulkan_backend() -> bool {
    USE_VULKAN.load(Ordering::Relaxed)
}
/// config.h `finder_width`: popup width in pixels.
pub const FINDER_WIDTH: i32 = 300;
/// config.h `finder_rows`: maximum number of visible application rows.
pub const FINDER_ROWS: usize = 10;
/// dwm.c `FINDER_MARKER_WIDTH`: width of the separate white selection marker.
pub const FINDER_MARKER_WIDTH: i32 = 270;
/// config.h `finder_app_dirs`: scanned in this order, non-recursively.
pub const FINDER_APP_DIRS: &[&str] = &[
    "~/.local/share/applications",
    "/usr/local/share/applications",
    "/usr/share/applications",
    "~/.local/share/flatpak/exports/share/applications",
    "/var/lib/flatpak/exports/share/applications",
];

/// Clipboard popup dimensions and card geometry, matching the Super+V panel.
/// The width shows three full text cards.
pub const CLIPBOARD_WIDTH: i32 = 471;
pub const CLIPBOARD_HEIGHT: i32 = 132;
/// Height of the clock/search header above the cards.
pub const CLIPBOARD_SEARCH_H: i32 = 40;
/// A text card matches the strip's 16:9 card aspect ratio (149x84).
pub const CLIPBOARD_TEXT_CARD_W: i32 = 149;
pub const CLIPBOARD_IMAGE_CARD_MIN_W: i32 = 72;
#[allow(dead_code)]
pub const CLIPBOARD_IMAGE_CARD_MAX_W: i32 = 200;
/// Horizontal distance one mouse wheel notch scrolls the card strip.
pub const CLIPBOARD_WHEEL_STEP: i32 = 48;
/// Duration of the eased horizontal scroll settle.
pub const CLIPBOARD_SCROLL_MS: u64 = 180;
/// Maximum number of persisted clipboard entries.
pub const CLIPBOARD_MAX_ITEMS: usize = 100;
/// Maximum total bytes of persisted clipboard images.
pub const CLIPBOARD_MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// Delay before a dirty clipboard index is flushed to disk.
pub const CLIPBOARD_SAVE_DELAY_MS: u64 = 750;
/// Keep X's screen-saver timeout and DPMS off while an MPRIS player reports
/// playback. Paused players do not inhibit, so an idle desktop still dims as
/// usual once playback stops.
pub const INHIBIT_DIM_WHILE_PLAYING: bool = true;
/// config.def.h `smartgaps`: no outer gap when a monitor shows one window.
pub const SMARTGAPS: bool = false;

/// config.def.h `gappih`: gap between windows stacked top and bottom.
pub const GAPPIH: i32 = 14;
/// config.def.h `gappiv`: gap between windows placed side by side.
pub const GAPPIV: i32 = 14;
/// config.def.h `gappoh`: top and bottom margin to the screen edge.
pub const GAPPOH: i32 = 14;
/// config.def.h `gappov`: left and right margin to the screen edge.
pub const GAPPOV: i32 = 14;

/// config.def.h `borderpx`: border width of windows and the bar.
pub const BORDERPX: i32 = 2;
/// Pixels outside a window's frame that belong to its resize border (in the
/// gap). Together with the inner half this gives a Windows-style grab area.
pub const RESIZE_OUTER_PX: i32 = 2;
/// Pixels inside a window's frame that belong to its resize border, covering
/// the painted border. Hovering here shows a resize cursor and a plain left
/// click starts a resize.
pub const RESIZE_INNER_PX: i32 = 2;
/// How far from each physical corner the diagonal two-axis resize band starts.
/// The corner is cut before the corner point, so the diagonal grip is long
/// enough to hover instead of requiring a hit on the tiny corner itself.
pub const RESIZE_CORNER_PX: i32 = 24;
/// Pixels the first press of a keyboard resize key changes an edge by.
pub const KEYBOARD_RESIZE_STEP: i32 = 20;
/// Pixels the first press of a keyboard move key shifts a floating window by.
pub const KEYBOARD_MOVE_STEP: i32 = 20;
/// Pixels each 60 Hz repeat tick moves or resizes while the key is held.
pub const KEYBOARD_REPEAT_STEP: i32 = 4;

/// Hyprland `dwindle:split_width_multiplier`: a tile splits left/right when its
/// width is greater than its height times this value. The default is 1.0.
pub const DWINDLE_SPLIT_WIDTH_MULTIPLIER: f64 = 1.0;
/// First child's share of a new dwindle split. Hyprland's default
/// `dwindle:default_split_ratio` is 1.0, which makes the first child
/// `box.w / 2 * 1.0`, i.e. half the box.
pub const DWINDLE_DEFAULT_SPLIT_SHARE: f64 = 0.5;
/// config.def.h `colors[SchemeNorm][ColBorder]`: border of unfocused windows.
pub const COL_NORM_BORDER: u32 = 0x27372d;
/// config.def.h `colors[SchemeSel][ColBorder]`: border of the focused window.
pub const COL_SEL_BORDER: u32 = 0x94E2D5;

/// dwm.c `CLOCK_ANIMATE`: the clock bar grows with the audio level. 0 disables it.
pub const CLOCK_ANIMATE: bool = true;
/// dwm.c `CLOCK_ANIM_EXTRA`: most px each side grows past the clock text.
/// Left and right are measured independently, so the full bar can grow by
/// twice this value when both channels are loud.
pub const CLOCK_ANIM_EXTRA: i32 = 50;
/// Adaptive RMS normalization: target output RMS. Gain is adjusted so a quiet
/// or loud source still lands near this level, which keeps the bar useful
/// without touching playback audio.
pub const CLOCK_RMS_TARGET: f32 = 0.08;
/// Gain bounds for the visualizer only. 100 is +40 dB.
pub const CLOCK_GAIN_MIN: f32 = 0.01;
pub const CLOCK_GAIN_MAX: f32 = 100.0;
/// Denominator floor when computing gain, plus the gate below which gain is
/// held instead of boosted (so silence/noise is not amplified).
pub const CLOCK_RMS_FLOOR: f32 = 0.001;
pub const CLOCK_RMS_GATE: f32 = 0.0008;
/// Gain smoothing time constant, in seconds. Long enough to track overall
/// loudness rather than each beat, so dynamics reach the bar instead of being
/// compressed away. Smoothing happens in log space.
pub const CLOCK_GAIN_ADAPT_SECS: f32 = 0.8;
/// dBFS floor of the one-bar meter. -40..0 dB maps to 0..CLOCK_ANIM_EXTRA px.
/// A narrower range leaves more pixels for the crest of each beat.
pub const CLOCK_METER_MIN_DB: f32 = -40.0;
/// Expected peak/RMS ratio of the normalized signal. Levels near this crest
/// are the visual center; expansion pushes below it down and peaks further up.
pub const CLOCK_EXPECTED_CREST: f32 = 3.0;
pub const CLOCK_DYNAMIC_EXPAND: f32 = 1.7;
/// Clock animation widths are quantized to this many pixels. Fewer, larger
/// resizes mean fewer damaged regions for the compositor to repaint.
pub const CLOCK_ANIM_STEP: i32 = 2;
/// Duration of the per-character clock text roll. Changed digits slide up
/// while their replacements enter from below, on the same 60 Hz bar tick as
/// the visualizer.
pub const CLOCK_TEXT_ROLL_MS: u64 = 1000;
/// dwm.c `PW_MONITOR_SINK`: capture system output (true) or the microphone (false).
pub const PW_MONITOR_SINK: bool = true;
/// Buffer size the clock's capture stream asks PipeWire for (`node.latency`),
/// as `frames/rate`. The visualizer samples at about 60 Hz, so ~23 ms buffers
/// are plenty; a tiny quantum wakes the capture thread thousands of times a
/// second for no visible gain. Forcing the graph quantum with
/// `clock.force-quantum` overrides this request.
pub const PW_CAPTURE_LATENCY: &str = "1024/48000";
