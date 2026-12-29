use smallvec::SmallVec;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::ffi::{c_uint, c_ulong};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use input::event::gesture::{
    GestureEndEvent, GestureEventCoordinates, GestureEventTrait, GestureSwipeEvent,
};
use input::event::{DeviceEvent, Event as InputEvent, EventTrait as InputEventTrait, GestureEvent};
use input::{Device, DeviceCapability, Libinput, LibinputInterface, SendEventsMode};

use x11::keysym::{
    XK_Alt_L, XK_Alt_R, XK_Control_L, XK_Control_R, XK_Escape, XK_Hyper_L, XK_Hyper_R,
    XK_ISO_Level3_Shift, XK_ISO_Level5_Shift, XK_Meta_L, XK_Meta_R, XK_Shift_L, XK_Shift_R,
    XK_Super_L, XK_Super_R, XK_bracketright,
};
use x11::xlib;
use x11::xrender;
use x11rb::connection::Connection;
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::Event;
use x11rb::protocol::randr;
use x11rb::protocol::shape::{ConnectionExt as ShapeConnectionExt, SK, SO};
use x11rb::protocol::xinput::{self, ConnectionExt as InputConnectionExt};
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ButtonIndex, ButtonPressEvent, ButtonReleaseEvent, CONFIGURE_NOTIFY_EVENT,
    ChangeWindowAttributesAux,
    ClientMessageEvent, ClipOrdering, ColormapAlloc, ConfigWindow, ConfigureNotifyEvent,
    ConfigureWindowAux, ConnectionExt, CreateWindowAux, EnterNotifyEvent, EventMask, FocusInEvent,
    GrabMode, GrabStatus, Gravity, InputFocus, KeyPressEvent, LeaveNotifyEvent, ModMask,
    MotionNotifyEvent, PropMode, Rectangle, StackMode, Window, WindowClass,
};
use x11rb::protocol::xtest::ConnectionExt as XTestConnectionExt;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

macro_rules! yt_log {
    ($($arg:tt)*) => {
        crate::rwm_bridge::write_yt_log(format_args!($($arg)*))
    };
}

use crate::bar::{
    BAR_BACKGROUND_PIXEL, BAR_TRANSPARENT_PIXEL, BARGAP, CLIENT_ICON_LEFT_PAD, CLIENT_ICON_SIZE,
    CLIENT_ICON_SPACING, CLOCKPAD, CursorLoader, LAUNCHERS, LAYOUT_SYMBOL, Metrics,
    SYSTRAY_SPACING, TAG_LABEL, TAGS, TRAY_ICON_MAX, TRAY_ICON_MIN, VERTPADBAR,
};
use crate::clock::ClockGl;
use crate::config::{self, BORDERPX, FLOATBAR, TOPBAR, TRAY_MENUS_ABOVE_BAR};
use crate::drw::Drw;
use crate::finder::Finder;
use crate::keys::{self, Action, Direction, GapScope, Key, MOD_4, TAG_COUNT, TAGMASK};
use crate::tree::{self, Gaps, Node, Rect};

pub type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

const LOCK_MASK: u16 = 1 << 1;
const MOD2_MASK: u16 = 1 << 4;
/// dwm's CLEANMASK: every modifier except CapsLock and NumLock (Mod2 here).
const CLEAN_MASK: u16 = 0xFD & !MOD2_MASK;
/// ICCCM `WM_STATE` values. The atom is interned in `Atoms` (it is not one of
/// X11's predefined atoms); only these numbers are fixed by the spec.
const WM_STATE_WITHDRAWN: u32 = 0;
const WM_STATE_NORMAL: u32 = 1;
const WM_STATE_ICONIC: u32 = 3;
/// Icon id ranges reserved by the dock. Window icons use the small monotonic
/// ids handed out by `icon_seq`, so these high bits cannot collide.
const DOCK_PINNED_ICON_BASE: u64 = 1 << 63;
const DOCK_PLACEHOLDER_ICON: u64 = 1 << 62;

/// Pointer motion throttle during a drag, matching dwm's `1000 / 60`.
const DRAG_FRAME: Duration = Duration::from_millis(16);
/// The one cadence for every animated bar value. Clock levels and scrolling
/// titles advance on this same grid, so redraws never come from two timers
/// with different phases. 1000 / 60 rounded up to whole microseconds.
const BAR_TICK: Duration = Duration::from_micros(16_667);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OsdKind {
    Volume,
    Brightness,
}

#[derive(Clone, Copy, Debug)]
struct Osd {
    kind: OsdKind,
    value: i32,
    muted: bool,
    shown_at: Instant,
    width: i32,
    /// Progress of the lighter-green fill animation.
    anim_started: Instant,
    fill_from: f32,
    fill_value: f32,
}

const OSD_TIMEOUT: Duration = Duration::from_millis(1400);
const OSD_FILL: Duration = Duration::from_millis(160);
/// `poll()` has millisecond resolution, so accept a wakeup up to 1 ms early.
/// Otherwise a 16 ms return skips the next 16.67 ms slot and halves the rate.
const TICK_GRACE: Duration = Duration::from_millis(1);
/// The root window does not select pointer motion, so moving over the bare
/// desktop produces no crossing event. Sample the pointer at this interval so
/// the clock highlight still follows the mouse between monitors.
/// Slow fallback for wakeups that only background threads can cause (PipeWire
/// levels and MPRIS snapshots). Used when no bar animation is active.
const IDLE_POLL: Duration = Duration::from_millis(500);
/// While the pointer is on a fullscreen monitor the bar is not mapped, so none
/// of the 60 fps bar work is needed. Wake only this slowly to drain D-Bus
/// notifications (delivered over a channel, not an X event) before they can
/// pile up and pop up on resume.
const FULLSCREEN_IDLE_POLL: Duration = Duration::from_millis(500);
/// Scrolling title moves one pixel every two bar ticks (~33 ms). A separate
/// timer used to fire between ticks and produced uneven redraw gaps.
const SCROLL_TICKS: u32 = 2;
/// Don't repaint the MPRIS panel until the interpolated progress bar would
/// move by about a pixel. This replaces the old once-per-second Position poll.
const PROGRESS_EPSILON: f32 = 0.005;
/// Space left around a centered dialog so it does not touch the screen edges.
const FLOAT_MARGIN: i32 = 20;
/// Default outer size for a floating window that publishes no size hints.
const DEFAULT_FLOAT_W: i32 = 600;
const DEFAULT_FLOAT_H: i32 = 400;

/// AnDWM's three-finger workspace swipe constants.
const TOUCHPAD_SWIPE_SPEED: f64 = 0.20;
const TOUCHPAD_SWIPE_EPSILON: f64 = 0.5;
const TOUCHPAD_SWIPE_RETURN_STEPS: usize = 9;
const TOUCHPAD_SWIPE_RETURN_DELAY: Duration = Duration::from_nanos(16_000_000);
const TOUCHPAD_DEFAULT_WIDTH_MM: f64 = 100.0;

/// Wrap a tag index exactly like C's `(index + LENGTH(tags)) % LENGTH(tags)`.
fn wrap_tag(index: i32) -> usize {
    index.rem_euclid(TAG_COUNT as i32) as usize
}

/// Pixel distance before clamping, matching AnDWM's progress formula.
fn swipe_progress_px(direction: i32, dx_mm: f64, width_px: i32, width_mm: f64) -> f64 {
    if width_mm <= 0.0 {
        return 0.0;
    }
    direction as f64 * dx_mm * width_px as f64 * TOUCHPAD_SWIPE_SPEED / width_mm
}

/// libinput asks the WM to open device nodes itself. Rust's `OpenOptions`
/// already sets `O_CLOEXEC`, so only the requested access mode is needed.
struct TouchpadInterface;

impl LibinputInterface for TouchpadInterface {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> std::result::Result<OwnedFd, i32> {
        let access = flags & libc::O_ACCMODE;
        OpenOptions::new()
            .custom_flags(flags)
            .read(access == libc::O_RDONLY || access == libc::O_RDWR)
            .write(access == libc::O_WRONLY || access == libc::O_RDWR)
            .open(path)
            .map(|file| -> OwnedFd { File::from(file).into() })
            .map_err(|err| err.raw_os_error().unwrap_or(libc::EIO))
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        drop(fd);
    }
}

/// rwm only uses libinput for swipe gestures; the X server already delivers
/// the pointer and keyboard. A udev libinput context opens every device in the
/// seat, so leaving the mouse enabled makes the WM read and decode every
/// motion event a second time while the pointer moves. Suspending the devices
/// without gesture support closes their fds and removes them from libinput's
/// event loop, so only touchpads keep generating work.
fn suspend_without_gestures(device: &Device) {
    if !device.has_capability(DeviceCapability::Gesture) {
        let _ = device.config_send_events_set_mode(SendEventsMode::DISABLED);
    }
}

/// One client's committed geometry while a workspace slide is in progress.
/// Incoming windows follow AnDWM's `xmapclient()` path, so their live map and
/// state properties change during the preview. The selected tag and EWMH
/// desktop stay on the committed tag the whole time.
#[derive(Clone, Copy)]
struct SwipeClient {
    win: Window,
    /// Geometry under the committed tag set.
    geom: Rect,
    /// Geometry the window will have under the previewed tag.
    target_geom: Rect,
    is_current: bool,
    is_target: bool,
    /// Map state on the committed tag before the preview changed it.
    #[allow(dead_code)]
    was_mapped: bool,
    /// True when the preview mapped an incoming window through the WM path.
    preview_mapped: bool,
}

#[derive(Default)]
struct SwipeState {
    active: bool,
    monitor: Option<usize>,
    base: Option<usize>,
    target: Option<usize>,
    direction: i32,
    dx_mm: f64,
    dy_mm: f64,
    width_mm: f64,
    marker_active: bool,
    saved: Vec<SwipeClient>,
}

/// Whether a held direction key moves the window or resizes an edge. The
/// resize amount is +1 for grow and -1 for shrink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowKeyMode {
    Move,
    Resize(i32),
}

#[derive(Clone, Copy, Debug)]
struct HeldWindowKey {
    code: u8,
    dir: Direction,
    mode: WindowKeyMode,
}

/// Direction keys currently held down. X's own auto-repeat is intentionally
/// ignored: the first press moves once and the 60 Hz tick keeps moving until
/// `query_keymap` shows every key released. That makes simultaneous keys (for
/// example i+l for top-right) combine into one diagonal step.
struct WindowKeyState {
    // At most one entry per direction (four keys), so keep them inline.
    held: SmallVec<[HeldWindowKey; 4]>,
    next: Instant,
}

impl WindowKeyState {
    fn new() -> Self {
        Self {
            held: SmallVec::new(),
            next: Instant::now(),
        }
    }

    fn is_active(&self) -> bool {
        !self.held.is_empty()
    }

    /// Returns true when this key was not already held, so auto-repeat does
    /// not apply an extra immediate step on top of the timer.
    fn add(&mut self, code: u8, dir: Direction, mode: WindowKeyMode) -> bool {
        if self.held.iter().any(|k| k.code == code) {
            return false;
        }
        self.held.push(HeldWindowKey { code, dir, mode });
        true
    }

    fn retain_down(&mut self, is_down: impl Fn(u8) -> bool) {
        self.held.retain(|k| is_down(k.code));
    }

    fn directions(&self, mode: WindowKeyMode) -> SmallVec<[Direction; 4]> {
        let mut dirs = SmallVec::new();
        for key in &self.held {
            if key.mode == mode && !dirs.contains(&key.dir) {
                dirs.push(key.dir);
            }
        }
        dirs
    }

    /// Combined unit vector of all held move keys, for example (1, -1) for
    /// right+top.
    fn move_vector(&self) -> (i32, i32) {
        let mut v = (0, 0);
        for dir in self.directions(WindowKeyMode::Move) {
            let (dx, dy) = dir.delta(1);
            v.0 += dx;
            v.1 += dy;
        }
        v
    }
}

/// The parts of `WM_NORMAL_HINTS` dwm's `updatesizehints()` keeps, plus the
/// position/size a client asked for. Zero means "not specified", as in the C
/// version. Sizes are client sizes, without the border, because that is what
/// `constrain_size()` operates on.
#[derive(Clone, Copy, Debug, Default)]
struct SizeHints {
    min_w: i32,
    min_h: i32,
    max_w: i32,
    max_h: i32,
    base_w: i32,
    base_h: i32,
    inc_w: i32,
    inc_h: i32,
    min_aspect: f64,
    max_aspect: f64,
    /// USPosition/PPosition: the requested position of the reference point
    /// selected by `gravity`.
    requested_pos: Option<(i32, i32)>,
    /// True for USPosition (an explicit user choice), false for PPosition.
    user_position: bool,
    /// USSize/PSize: the requested client size.
    requested_size: Option<(i32, i32)>,
    gravity: Option<Gravity>,
}

/// Offset from a hint's reference point to the top-left of the window, as
/// selected by `PWinGravity` (ICCCM 4.1.2.3). Most clients use NorthWest.
fn gravity_offset(gravity: Option<Gravity>, w: i32, h: i32) -> (i32, i32) {
    match gravity {
        Some(g) if g == Gravity::NORTH => (w / 2, 0),
        Some(g) if g == Gravity::NORTH_EAST => (w, 0),
        Some(g) if g == Gravity::WEST => (0, h / 2),
        Some(g) if g == Gravity::CENTER => (w / 2, h / 2),
        Some(g) if g == Gravity::EAST => (w, h / 2),
        Some(g) if g == Gravity::SOUTH_WEST => (0, h),
        Some(g) if g == Gravity::SOUTH => (w / 2, h),
        Some(g) if g == Gravity::SOUTH_EAST => (w, h),
        _ => (0, 0),
    }
}

/// Top-left corner that centers a `w`x`h` box in `area`, clamped so the whole
/// box stays inside it.
fn centered_in(area: Rect, w: i32, h: i32) -> (i32, i32) {
    let max_x = (area.x + area.w as i32 - w).max(area.x);
    let max_y = (area.y + area.h as i32 - h).max(area.y);
    (
        (area.x + (area.w as i32 - w) / 2).clamp(area.x, max_x),
        (area.y + (area.h as i32 - h) / 2).clamp(area.y, max_y),
    )
}

/// Pick one axis of the initial client size. A client may ask for a size, or
/// merely publish its base size; fall back to a modest dialog size otherwise.
fn hinted_axis(
    requested: Option<i32>,
    base: i32,
    min: i32,
    max: i32,
    inc: i32,
    fallback: i32,
) -> i32 {
    let mut v = requested.filter(|v| *v > 0).unwrap_or(base);
    if v <= 0 {
        v = fallback;
    }
    v = v.max(min).max(1);
    if max > 0 {
        v = v.min(max);
    }
    if inc > 0 {
        let anchor = base.clamp(1, v);
        v = anchor + ((v - anchor) / inc) * inc;
        v = v.max(min).max(1);
        if max > 0 {
            v = v.min(max);
        }
    }
    v
}

/// Initial outer geometry of a floating client. A client-requested position
/// that belongs to this monitor wins; a stale one from another monitor falls
/// back to centering on the transient parent or the monitor's work area.
fn floating_geometry(hints: &SizeHints, area: Rect, parent: Option<Rect>, border: i32) -> Rect {
    let avail_w = (area.w as i32 - 2 * FLOAT_MARGIN).max(1);
    let avail_h = (area.h as i32 - 2 * FLOAT_MARGIN).max(1);
    let cw = hinted_axis(
        hints.requested_size.map(|(w, _)| w),
        hints.base_w,
        hints.min_w,
        hints.max_w,
        hints.inc_w,
        DEFAULT_FLOAT_W.min(avail_w),
    );
    let ch = hinted_axis(
        hints.requested_size.map(|(_, h)| h),
        hints.base_h,
        hints.min_h,
        hints.max_h,
        hints.inc_h,
        DEFAULT_FLOAT_H.min(avail_h),
    );
    let mut rect = constrain_size(
        hints,
        Rect {
            x: 0,
            y: 0,
            w: (cw + 2 * border).max(1) as u32,
            h: (ch + 2 * border).max(1) as u32,
        },
        border,
        0,
    );
    rect.w = rect.w.min(avail_w.max(2 * border + 1) as u32);
    rect.h = rect.h.min(avail_h.max(2 * border + 1) as u32);

    // ICCCM distinguishes a weak PPosition ("program specified") from a strong
    // USPosition ("user specified"). Toolkits routinely publish PPosition=(0,0)
    // as a placeholder, and Electron-style clients may compute a real one for
    // a different monitor (or before the screens were arranged). Trust a user
    // position always, but only trust a program position that lands on this
    // monitor; anything else centers here instead of being clamped to an edge.
    let explicit_pos = hints.requested_pos.filter(|(x, y)| {
        if *x == 0 && *y == 0 && !hints.user_position {
            return false;
        }
        hints.user_position || area.contains(*x, *y)
    });
    let (x, y) = if let Some((hx, hy)) = explicit_pos {
        let (ox, oy) = gravity_offset(hints.gravity, rect.w as i32, rect.h as i32);
        (hx - ox, hy - oy)
    } else {
        centered_in(parent.unwrap_or(area), rect.w as i32, rect.h as i32)
    };
    let max_x = (area.x + area.w as i32 - rect.w as i32).max(area.x);
    let max_y = (area.y + area.h as i32 - rect.h as i32).max(area.y);
    Rect {
        x: x.clamp(area.x, max_x),
        y: y.clamp(area.y, max_y),
        w: rect.w,
        h: rect.h,
    }
}

/// The border width for a client. Delegates to the shared policy module so
/// parity tests cover this logic.
fn client_border(c: &Client) -> i32 {
    policy_client_border(c.fullscreen, c.below, c.sticky, BORDERPX)
}

/// dwm's `applysizehints()`: clamp a floating client's outer box to the hints
/// it published. Tiled clients keep the layout's size, as with dwm's
/// `resizehints = 0`.
fn constrain_size(hints: &SizeHints, rect: Rect, border: i32, min_bar_height: i32) -> Rect {
    let mut w = (rect.w as i32 - 2 * border).max(1);
    let mut h = (rect.h as i32 - 2 * border).max(1);
    w = w.max(min_bar_height);
    h = h.max(min_bar_height);

    let base_is_min = hints.base_w == hints.min_w && hints.base_h == hints.min_h;
    if !base_is_min {
        w -= hints.base_w;
        h -= hints.base_h;
    }
    if hints.min_aspect > 0.0 && hints.max_aspect > 0.0 {
        if hints.max_aspect < w as f64 / h as f64 {
            w = (h as f64 * hints.max_aspect + 0.5) as i32;
        } else if hints.min_aspect < h as f64 / w as f64 {
            h = (w as f64 * hints.min_aspect + 0.5) as i32;
        }
    }
    if base_is_min {
        w -= hints.base_w;
        h -= hints.base_h;
    }
    if hints.inc_w > 0 {
        w -= w % hints.inc_w;
    }
    if hints.inc_h > 0 {
        h -= h % hints.inc_h;
    }
    w = (w + hints.base_w).max(hints.min_w).max(1);
    h = (h + hints.base_h).max(hints.min_h).max(1);
    if hints.max_w > 0 {
        w = w.min(hints.max_w);
    }
    if hints.max_h > 0 {
        h = h.min(hints.max_h);
    }

    Rect {
        x: rect.x,
        y: rect.y,
        w: (w + 2 * border).max(2 * border + 1) as u32,
        h: (h + 2 * border).max(2 * border + 1) as u32,
    }
}

use crate::core::WinType;
use crate::core::policy::{
    client_border as policy_client_border, effective_gaps_for,
    has_fixed_size as policy_has_fixed_size, is_visible as policy_is_visible,
    map_allowed as policy_map_allowed,
    requests_fullscreen_size as policy_requests_fullscreen_size,
    should_apply_float_policy as policy_should_apply_float_policy,
    should_keep_current_selection,
    fullscreen_windows_on_monitor, wants_floating_policy, ClientState,
};

/// Menus, context popups and tooltips. These are the windows a tray app maps
/// when its icon is clicked; they are override-redirect far more often than
/// regular client windows.
fn is_popup_win_type(t: WinType) -> bool {
    matches!(
        t,
        WinType::Menu | WinType::DropdownMenu | WinType::PopupMenu | WinType::Tooltip
    )
}


/// True when the hints request a window that covers most of the work area,
/// like a fullscreen window that forgot to set `_NET_WM_STATE_FULLSCREEN`.
/// Such windows are tiled instead of floating so they do not cover the bar
/// and the whole monitor.
fn requests_fullscreen_size(hints: &SizeHints, work_w: i32, work_h: i32) -> bool {
    policy_requests_fullscreen_size(
        hints.requested_size.map(|(w, _)| w),
        hints.requested_size.map(|(_, h)| h),
        hints.min_w,
        hints.min_h,
        work_w,
        work_h,
    )
}

/// Floating policy shared by map time and later property updates. EWMH
/// dialog-like window types, transient/modal windows and fixed-size windows
/// stay outside the tiling tree. Fixed size is the fallback for clients that
/// never set `_NET_WM_WINDOW_TYPE`, as EWMH leaves the rest to the WM.
fn wants_floating(
    win_type: WinType,
    transient_for: Option<Window>,
    is_modal: bool,
    hints: &SizeHints,
) -> bool {
    wants_floating_policy(
        win_type,
        transient_for.is_some(),
        is_modal,
        policy_has_fixed_size(hints.min_w, hints.min_h, hints.max_w, hints.max_h),
    )
}

/// Whether an automatic property update may change a client's floating mode.
/// A manual Super+W toggle takes precedence for the rest of the window's
/// lifetime: GTK4 clients in particular refresh `WM_NORMAL_HINTS` right after
/// a resize, and re-running the policy on that notification would immediately
/// undo the user's choice. Without a manual choice, only apply a real change.
fn should_apply_float_policy(user_choice: Option<bool>, policy: bool, current: bool) -> bool {
    policy_should_apply_float_policy(user_choice, policy, current)
}

/// The map state we last told X to put a client in. `pending_unmaps` counts
/// UnmapNotify events from our own UnmapWindow requests that have not arrived
/// yet; an UnmapNotify with no such event outstanding came from the client.
#[derive(Clone, Copy, Default)]
struct MapTracking {
    mapped: bool,
    pending_unmaps: u32,
    /// Last iconic value published to the client. `None` until the first sync,
    /// so an adopted unmapped client still gets an IconicState property. Used
    /// to avoid rewriting both state properties on every layout pass.
    published_iconic: Option<bool>,
}

impl MapTracking {
    /// True when an UnmapWindow request must be sent. X emits no UnmapNotify
    /// for a window that is already unmapped, so do not count those.
    fn unmap(&mut self) -> bool {
        if !self.mapped {
            return false;
        }
        self.mapped = false;
        self.pending_unmaps += 1;
        true
    }

    /// A remap does not consume a pending unmap event: the event is still in
    /// the queue and still belongs to the WM's earlier request.
    fn map(&mut self) {
        self.mapped = true;
    }

    /// True when a server-generated UnmapNotify came from the client and should
    /// iconify it. Synthetic UnmapNotify events must not go through here: they
    /// are ICCCM withdrawals and must leave `pending_unmaps` alone, because our
    /// own real event may still be waiting in the queue behind them.
    fn consume_unmap(&mut self) -> bool {
        if self.pending_unmaps > 0 {
            self.pending_unmaps -= 1;
            return false;
        }
        if self.mapped {
            self.mapped = false;
            return true;
        }
        false
    }

    /// ICCCM §4.1.4: a client withdrawing a window unmaps it and sends a
    /// synthetic UnmapNotify. Mark it unmapped without consuming an in-flight
    /// unmap of ours, since the synthetic event can arrive before that real one.
    fn withdraw(&mut self) {
        self.mapped = false;
    }
}

pub struct Client {
    pub win: Window,
    pub tags: u32,
    pub mon: usize,
    /// `_NET_WM_PID`, used to place parentless popups (notifications) on the
    /// monitor already showing the rest of the application.
    pid: Option<u32>,
    /// dwm's `isfloating`: a floating window is outside the tiling tree.
    pub floating: bool,
    /// Set by Super+W. An explicit user choice outranks the automatic
    /// floating policy, so a later property update cannot undo it.
    float_override: Option<bool>,
    /// Monotonic stacking token. Adoption, raising a floating window and
    /// fullscreen/floating changes take a new token, so an overlay opened after
    /// a fullscreen request stays on top of it while the next fullscreen
    /// request covers the overlay again.
    stack_seq: u64,
    /// Temporarily outside the tiling tree while Super+drag moves it. Its tree
    /// leaf stays in place, so siblings expand until the drop reinserts it.
    dragging: bool,
    /// The outer box of a floating window, like dwm's `x`, `y`, `w` and `h`.
    pub geom: Rect,
    /// True while the WM still owns the floating geometry. Client or user
    /// placement clears it so later property updates do not move the window.
    auto_place: bool,
    /// dwm's `minw`, `basew`, `incw`, aspect and friends from `WM_NORMAL_HINTS`.
    hints: SizeHints,
    /// The input-only hover zones over the window's edges and corners, in the
    /// order of `tree::ZONE_EDGES`.
    pub edge_wins: [Window; 8],
    pub transient_for: Option<Window>,
    pub win_type: WinType,
    /// Firefox/Chromium Picture-in-Picture windows are browser-owned overlays,
    /// not browser workspaces. They are sticky and must not affect workspace
    /// browser transition detection.
    pub pip_wallpaper: bool,
    pub is_modal: bool,
    pub fullscreen: bool,
    pub maximized_horz: bool,
    pub maximized_vert: bool,
    pub above: bool,
    pub below: bool,
    pub demands_attention: bool,
    pub hidden: bool,
    /// Hidden because a fullscreen window covers this monitor. Set when a
    /// window enters fullscreen on floating windows that were already visible;
    /// new floating windows spawned afterwards stay mapped. Alt+Tab clears it
    /// so the window can be brought back while fullscreen is still active.
    pub fs_hidden: bool,
    pub sticky: bool,
    pub skip_taskbar: bool,
    pub skip_pager: bool,
    pub saved_geom: Option<Rect>,
    pub saved_floating: bool,
    pub take_focus: bool,
    pub wants_input: bool,
    pub urgent: bool,
    /// Cached `WM_CLASS` `(instance, class)` for dock grouping. Read once at
    /// adoption and refreshed on PropertyNotify; the dock never round-trips to
    /// every client on each frame.
    wm_class: Option<(String, String)>,
    /// Cached `_NET_WM_STRUT_PARTIAL`/`_NET_WM_STRUT` left/right/top/bottom.
    /// Read once when the client is managed and refreshed on PropertyNotify,
    /// so `update_workarea` never needs blocking X round-trips per client.
    strut: Option<[u32; 4]>,
}

/// Resize cursors from the user's cursor theme. `0` is `None`.
#[derive(Clone, Copy)]
struct ResizeCursors {
    moving: u32,
    horizontal: u32,
    vertical: u32,
    top_left: u32,
    top_right: u32,
    bottom_left: u32,
    bottom_right: u32,
}

/// The resize cursors, named as in AnDWM's `dwm.c` `init cursors`.
fn create_resize_cursors(cursors: &CursorLoader) -> ResizeCursors {
    ResizeCursors {
        moving: cursors.load("fleur"),
        horizontal: cursors.load("sb_h_double_arrow"),
        vertical: cursors.load("sb_v_double_arrow"),
        top_left: cursors.load("top_left_corner"),
        top_right: cursors.load("top_right_corner"),
        bottom_left: cursors.load("bottom_left_corner"),
        bottom_right: cursors.load("bottom_right_corner"),
    }
}

pub struct Monitor {
    pub rect: Rect,
    /// dwm's `wx`, `wy`, `ww`, `wh` and `by`, set by `update_bar_pos`.
    pub wx: i32,
    pub wy: i32,
    pub ww: i32,
    pub wh: i32,
    pub by: i32,
    pub tree: Option<Node>,
    /// dwm's `gappoh`, `gappov`, `gappih` and `gappiv` for this monitor.
    pub gaps: Gaps,
    pub tagset: [u32; 2],
    pub seltags: usize,
    pub curtag: usize,
    pub prevtag: usize,
    pub showbar: bool,
    pub showbars: [bool; TAGS + 1],
    pub sel: Option<Window>,
    pub barwin: Window,
    pub bartitlewin: Window,
    pub barkbwin: Window,
    /// The animated visualizer / popup surface. It owns the center input
    /// region and is painted without the clock text.
    pub barcenterwin: Window,
    /// `dwm-clock-ex`: the text clock in its own input-transparent window,
    /// fixed at the clock's base position over the animated center window.
    pub barclockwin: Window,
    pub barrightwin: Window,
    pub mpris_markerwin: Window,
    pub finder_markerwin: Window,
    /// Per-monitor bar colormap, freed at shutdown.
    colormap: u32,
    /// dwm's cached finder-marker stacking and last configured position.
    finder_marker_stacked: Cell<bool>,
    finder_marker_pos: Cell<Option<(i32, i32)>>,
    /// Cached result of the last `stack_finder()` call. Restacking the popup and
    /// marker while the pointer is over the marker generates crossing events,
    /// which used to feed back into another restack and make both flicker.
    finder_stacked: Cell<bool>,
    /// Auto-hiding application dock for this monitor.
    pub dock: crate::dock::DockPane,
}

use crate::ui::bar::{
    bar_widths, centered_bar_x, clock_bar_rect, clock_text_commands, center_commands,
    draw_bar, mpris_panel_commands, place_bar, tags_width,
    BarLayoutInput, BarWidths, BarWidthsInput,
};

/// Cache key for pixels drawn into a bar window. `edge_left`/`edge_right` are
/// only meaningful for the text clock window: they decide whether its vertical
/// border continues into the visualizer or must be suppressed to keep the bar
/// looking continuous.
#[derive(Clone, PartialEq, Eq)]
struct ClockDrawn {
    x: i32,
    y: i32,
    w: i32,
    text: String,
    edge_left: bool,
    edge_right: bool,
    /// Animation frame when the text is rolling. A static frame uses `None`,
    /// so an unchanged clock never repaints after the 180 ms transition ends.
    roll: Option<u32>,
}

/// Per-character clock text transition. `from` is only used to draw the
/// outgoing glyph; the incoming string stays in `Wm::clock`, so the fixed
/// window width and hit region come from the new time for the whole roll.
struct ClockTextRoll {
    from: String,
    started: Instant,
}

impl ClockTextRoll {
    /// Cubic ease-out, matching the clipboard's scroll settle. The glyphs
    /// themselves are aligned to whole pixels by the renderer, which keeps the
    /// texture cache small while the movement stays smooth.
    fn progress(&self, now: Instant) -> f32 {
        let t = now.duration_since(self.started).as_secs_f32()
            / (config::CLOCK_TEXT_ROLL_MS as f32 / 1000.0);
        let t = t.clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }

    fn frame(&self, now: Instant) -> u32 {
        (self.progress(now) * 255.0).round() as u32
    }

    fn done(&self, now: Instant) -> bool {
        now.duration_since(self.started) >= Duration::from_millis(config::CLOCK_TEXT_ROLL_MS)
    }
}

/// Who owns the shared center window. The WM_CLASS differs for each kind,
/// and Finder takes precedence over an already-open notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CenterKind {
    Dwm,
    Notification,
    History,
    Finder,
    Clipboard,
    Osd,
}

/// The last click on a tray icon, used to associate a window the app maps in
/// response with its icon. Toolkits don't agree on a hint for this: Qt uses
/// `WM_TRANSIENT_FOR`, GTK mostly uses a popup window type, and some apps set
/// neither. WM_CLASS plus a short grace period covers the last case.
struct TrayClick {
    at: Instant,
    class: Option<(String, String)>,
}

/// How long after a tray click a newly mapped window may still be adopted as
/// that icon's menu. Long enough for slow toolkits, short enough that an
/// unrelated window opened a second later is left alone.
const TRAY_MENU_GRACE: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct Atoms {
    wm_protocols: u32,
    wm_delete: u32,
    wm_take_focus: u32,
    wm_state: u32,
    wm_change_state: u32,
    wm_transient_for: u32,
    net_wm_name: u32,
    net_wm_icon: u32,
    net_wm_pid: u32,
    net_wm_window_type: u32,
    net_wm_window_type_dialog: u32,
    net_wm_window_type_utility: u32,
    net_wm_window_type_toolbar: u32,
    net_wm_window_type_menu: u32,
    net_wm_window_type_dropdown_menu: u32,
    net_wm_window_type_popup_menu: u32,
    net_wm_window_type_tooltip: u32,
    net_wm_window_type_notification: u32,
    net_wm_window_type_splash: u32,
    net_wm_window_type_dock: u32,
    net_wm_window_type_desktop: u32,
    net_wm_state: u32,
    net_wm_state_fullscreen: u32,
    net_wm_state_above: u32,
    net_wm_state_below: u32,
    net_wm_state_modal: u32,
    net_wm_state_demands_attention: u32,
    net_wm_state_hidden: u32,
    net_wm_state_sticky: u32,
    net_wm_state_skip_taskbar: u32,
    net_wm_state_skip_pager: u32,
    net_wm_state_maximized_vert: u32,
    net_wm_state_maximized_horz: u32,
    net_active_window: u32,
    net_client_list: u32,
    net_client_list_stacking: u32,
    net_supported: u32,
    net_supporting_wm_check: u32,
    net_wm_desktop: u32,
    #[allow(dead_code)]
    net_wm_allowed_actions: u32,
    net_wm_ping: u32,
    net_close_window: u32,
    #[allow(dead_code)]
    net_move_resize_window: u32,
    #[allow(dead_code)]
    net_request_frame_extents: u32,
    net_workarea: u32,
    net_wm_strut: u32,
    net_wm_strut_partial: u32,
    #[allow(dead_code)]
    net_showing_desktop: u32,
    net_number_of_desktops: u32,
    net_current_desktop: u32,
    #[allow(dead_code)]
    net_desktop_names: u32,
    utf8_string: u32,
    #[allow(dead_code)]
    motif_wm_hints: u32,
    no_animation: u32,
    rwm_monitor: u32,
    wm_role: u32,
    manager: u32,
    net_system_tray_opcode: u32,
    net_system_tray_orientation: u32,
    net_system_tray_visual: u32,
    xembed: u32,
    xembed_info: u32,
    targets: u32,
}

/// Lazy desktop-file/icon state for one pinned launcher. The four `.desktop`
/// reads and icon decodes happen on the first dock frame that needs them, not
/// while the WM is starting.
pub struct PinnedRuntime {
    desc: Option<crate::dock::PinnedDesktop>,
    desc_tried: bool,
    icon: Option<std::sync::Arc<crate::dock::DockIcon>>,
    icon_tried: bool,
}

pub struct Wm {
    pub conn: RustConnection,
    pub root: Window,
    pub monitors: Vec<Monitor>,
    /// Newest first, like dwm's client list. Its order is the focus and move order.
    pub clients: Vec<Client>,
    /// `win -> index in clients`, so the dozens of per-event lookups are O(1)
    /// instead of a linear scan. Rebuilt whenever `clients` is reordered or a
    /// client is added or removed (all O(n) anyway).
    client_index: RefCell<HashMap<Window, usize>>,
    /// Last stacking token handed out by `next_stack_seq`.
    stack_seq: u64,
    /// Iconified clients in the order they were unmapped. `Deiconify` restores
    /// the newest hidden client belonging to the selected monitor's tag set, so
    /// any number of windows can be hidden and restored one by one without
    /// leaving the current workspace.
    iconified_stack: Vec<Window>,
    /// The WM's view of each managed client's X map state, including unmap
    /// events we still owe from our own UnmapWindow requests. Those events are
    /// not a withdraw; any other UnmapNotify means the client unmapped itself
    /// (e.g. closing to the tray) and must be treated as iconification.
    client_maps: RefCell<HashMap<Window, MapTracking>>,
    pub selmon: usize,
    keys: Vec<Key>,
    keysyms: Vec<u32>,
    min_keycode: u8,
    max_keycode: u8,
    /// Direction keys held down for smooth, combined move/resize.
    window_keys: WindowKeyState,
    atoms: Atoms,
    /// Text measuring for the layout, on the same Xlib display as `drw`.
    metrics: Metrics,
    /// Xlib/Xft/XRender drawing, like C dwm's `drw`.
    drw: Drw,
    /// ARGB drawing context for the transparent `dwm-clock-ex` text window.
    /// `None` when the server has no ARGB visual, in which case the clock
    /// window falls back to the root-depth opaque drawing path.
    clock_drw: Option<Drw>,
    /// Drawing context for the dock pill. It uses the same ARGB visual as the
    /// clock when available, so the rounded panel and icon edges stay
    /// translucent, and falls back to the root visual otherwise.
    dock_drw: Drw,
    /// Whether `dock_drw` and the dock windows use the ARGB visual. False when
    /// the server has none or ARGB creation failed, in which case the pill is
    /// opaque but still drawn through the same path.
    dock_argb: bool,
    /// Decoded `_NET_WM_ICON` pixels at dock resolution, keyed by window. The
    /// bar keeps its own 21 px cache; both are dropped when the property
    /// changes.
    dock_icon_cache: RefCell<HashMap<Window, Option<std::sync::Arc<crate::dock::DockIcon>>>>,
    /// Lazy icon/desktop state of the pinned apps in `config::DOCK_APPS`.
    dock_pinned: RefCell<Vec<PinnedRuntime>>,
    /// Fallback glyph shared by windows that publish no `_NET_WM_ICON`.
    dock_placeholder: RefCell<Option<std::sync::Arc<crate::dock::DockIcon>>>,
    /// Set whenever the dock content or window membership may have changed, so
    /// the main loop schedules a refresh even when the bar itself is idle.
    dock_dirty: bool,
    /// Last drawing key committed to each dock window. An unchanged dock sends
    /// no X requests, matching the bar-section caching in `bar_drawn`.
    dock_drawn: RefCell<HashMap<Window, String>>,
    /// OpenGL glyph renderer for the transparent clock text window, reusing the
    /// same FreeType/HarfBuzz path as Finder and the clipboard. Glyph textures
    /// and shaper results stay cached between animation frames.
    clock_gl: Option<ClockGl>,
    /// Last clock/visualizer window state, so animation only repaints when it
    /// changes. Shared by the center visualizer and the separate text window.
    clock_drawn: RefCell<HashMap<Window, ClockDrawn>>,
    visual_id: u32,
    depth: u8,
    /// dwm's `finder_argb_visual`/`finder_argb_depth`/`finder_argb_colormap`:
    /// the 32-bit alpha visual used only by each monitor's center clock window.
    /// A zero `finder_argb_visual` means no ARGB visual is available (or ARGB
    /// creation failed), so the center window uses the root visual like the
    /// rest of the bar.
    finder_argb_visual: u32,
    finder_argb_depth: u8,
    finder_argb_colormap: u32,
    /// Same visual as `finder_argb_visual`, as the Xlib pointer needed to make
    /// an XRender picture for the 32-bit window.
    finder_argb_visual_ptr: *mut xlib::Visual,
    clock: String,
    /// In-flight per-character roll between the previous and current time.
    clock_text_roll: Option<ClockTextRoll>,
    /// Shared PipeWire levels for the animated clock width. It is sampled in
    /// the main loop instead of a separate fixed-cadence thread, so there is no
    /// second 60 Hz wakeup just to publish a few atomics.
    clock_level: Option<crate::sound::Level>,
    /// Smoothed adaptive gain per side, applied before the dBFS mapping.
    clock_gain_left: f32,
    clock_gain_right: f32,
    /// Last time the level was sampled, on the shared `BAR_TICK` grid.
    clock_anim_last: Instant,
    /// px the clock bar grows past its text width on the selected monitor.
    /// The left and right extras are independent, so stereo audio grows the
    /// window toward the side that is actually playing.
    clock_extra_left: i32,
    clock_extra_right: i32,
    /// Freedesktop system tray: selection owner and the docked XEMBED icons.
    tray: crate::tray::Tray,
    /// Windows opened from a tray icon that must stay stacked above the bar.
    /// Both popup windows and full client windows the app opens from the icon
    /// can land here; only the stacking is changed, never their layout.
    tray_menus: RefCell<Vec<Window>>,
    /// Override-redirect menus, context popups and tooltips opened by ordinary
    /// clients. They are not managed, so X will not keep them above a client
    /// that is mapped or raised later. Only stacking is touched here.
    popup_windows: RefCell<Vec<Window>>,
    /// Other unmanaged override-redirect root children (hintless popups, OSDs).
    /// They are kept above clients but below the always-on-top bar layer.
    overlay_windows: RefCell<Vec<Window>>,
    /// Most recent ButtonPress delivered to a tray icon or the tray container.
    tray_click: RefCell<Option<TrayClick>>,
    /// Typed top-right bar values and `kbstr` (keyboard layout).
    bar_status: crate::status::Status,
    kbstr: String,
    /// Set by an event that may change what the bar shows. Window motion and
    /// client configure events deliberately do not set it.
    bar_dirty: bool,
    /// True while the pointer's monitor shows a fullscreen window. The timed
    /// bar tick (visualizer, status, scrolling titles and repaints) is suspended
    /// then; named refreshes still run so entering and leaving fullscreen is
    /// drawn exactly once. The PipeWire sampler is paused along with it.
    bar_suspended: bool,
    /// Exposed bar windows must repaint even when their contents are unchanged.
    /// Only these windows are forced, as in dwm's per-monitor `expose()`.
    force_windows: RefCell<HashSet<Window>>,
    /// Bar windows currently mapped. Map/unmap requests are only sent when the
    /// desired state changes, not on every frame.
    bar_mapped: RefCell<HashSet<Window>>,
    /// Last drawing key committed to each bar window. An unchanged section is
    /// not copied again, so an idle frame sends no X requests at all.
    bar_drawn: RefCell<HashMap<Window, String>>,
    /// Whether each monitor's clock window is currently mapped. A remap must
    /// repaint it even if its text and geometry match the cache.
    center_shown: RefCell<Vec<bool>>,
    /// Last names read from clients, so frame builds don't need round trips.
    name_cache: RefCell<HashMap<Window, String>>,
    /// Decoded `_NET_WM_ICON` pixels of the title bar's icons. `None` is cached
    /// too, so clients without the property are not polled every frame.
    icon_cache: RefCell<HashMap<Window, Option<crate::icon::ClientIcon>>>,
    /// Monotonic version handed to decoded icons, used in draw keys and caches.
    icon_seq: Cell<u64>,
    /// Last geometry sent to each managed window, so unchanged layouts cost no
    /// configure requests. The last field is the border width, or `None` for
    /// InputOnly windows where the border field must be omitted.
    geom_cache: RefCell<HashMap<Window, (i32, i32, u32, u32, Option<u32>)>>,
    /// Resize zones owned by this WM. Only newly exposed zones need mapping.
    mapped_zones: RefCell<HashSet<Window>>,
    status: crate::status::StatusSampler,
    mpris_rx: Receiver<crate::mpris::Snapshot>,
    mpris: crate::mpris::Snapshot,
    /// Disables X's screen-saver/DPMS while MPRIS reports playback, so a
    /// video left running does not dim the monitor after the idle timeout.
    dim: crate::dim::DimGuard,
    yt_rx: Receiver<crate::rwm_bridge::YoutubeState>,
    yt: crate::rwm_bridge::YoutubeState,
    yt_last_seen: Option<Instant>,
    /// Monitors where the leave edge has sent the open-PiP chord. The PiP
    /// window may still be in flight when a fast return arrives, so the edge
    /// decision treats it as open until the close chord is sent or the window
    /// goes away.
    pip_open_requested: HashSet<usize>,
    /// Monitors waiting for that in-flight PiP window to be mapped before the
    /// close chord can be sent. Waiting on the MapNotify avoids a timer.
    pip_close_on_map: HashSet<usize>,
    /// The browser window that most recently received the open chord. The PiP
    /// overlay has no `WM_TRANSIENT_FOR`, so this is what lets the close go
    /// back to the same window when several browsers share a monitor.
    pip_owner: HashMap<usize, Window>,
    mpris_scroll_text: String,
    /// Last progress value sent to the bar, for change detection without an
    /// MPRIS Position poll.
    last_progress: Option<f32>,
    mpris_scroll_px: u32,
    /// Earliest tick at which the scrolling title may advance. Keeping a
    /// deadline instead of an accumulator locks scrolling to the bar grid.
    mpris_scroll_next: Instant,
    mpris_hovered: bool,
    mpris_marker_hovered: bool,
    mpris_volume_drag: bool,
    mpris_volume_pending: Option<(f32, Instant)>,
    mpris_volume_last_sent_at: Option<Instant>,
    mpris_marker_rect: Option<(i32, i32, i32, i32)>,
    /// Whether each monitor's top-right bar was raised above client windows for
    /// the expanded MPRIS panel, so it can be lowered again when the panel
    /// collapses.
    mpris_bar_raised: RefCell<Vec<bool>>,
    /// First event code of the XKB extension, or 0 when it is unavailable.
    xkb_event_base: u8,
    /// dwm's `enablegaps`, toggled by `ToggleGaps`.
    gaps_enabled: bool,
    resize_cursors: ResizeCursors,
    /// Hand cursor for the clickable tag/workspace strip.
    tag_cursor: u32,
    /// Modal application launcher, including its GL/presentation resources.
    finder: Finder,
    /// Clipboard history strip and hidden CLIPBOARD owner window.
    clipboard: crate::clipboard::Clipboard,
    /// Whether the clipboard modal owns the keyboard and root pointer grabs.
    clipboard_grabbed: bool,
    /// Focus to restore when the clipboard modal closes.
    clipboard_saved_focus: Window,
    /// Whether the clipboard panel's center window currently shows the hand
    /// cursor over a draggable card.
    clipboard_hand_cursor: bool,
    /// Freedesktop notifications and AnDWM's hover history, drawn through the
    /// same center ARGB window as Finder.
    notification: crate::notification::NotificationManager,
    /// Fullscreen state of the selected monitor, tracked so entering fullscreen
    /// clears the popup exactly once like dwm's `updatefullscreenstatus`.
    notification_fullscreen: bool,
    /// Last center-window owner observed by `refresh`. Pointer events can close
    /// history before `refresh` starts, so this remembers that a repaint of the
    /// normal clock is needed even when the manager already reports inactive.
    notification_center_active_last: bool,
    /// Set when the center window was remapped under a live notification, so a
    /// cached GL frame is not treated as already presented on the new window.
    notification_force: Cell<bool>,
    /// Last WM_CLASS written to each center window.
    center_kind: RefCell<Vec<CenterKind>>,
    /// Whether this WM currently owns the modal keyboard and root pointer grabs.
    finder_grabbed: bool,
    /// X input focus captured before Finder opened. Finder keeps focus on its
    /// popup while active, then restores this window when it closes.
    finder_saved_focus: Option<Window>,
    /// Last X input focus rwm deliberately requested. FocusIn on a different
    /// window means a client (or an X focus revert) moved the keyboard without
    /// going through the selection, so focus() puts it back. This keeps the
    /// border colour, _NET_ACTIVE_WINDOW and what picom sees in agreement.
    intended_focus: Option<Window>,
    /// Window currently carrying the selected border colour. `focus()` only
    /// recolours the windows whose colour actually changed instead of sending
    /// one ChangeWindowAttributes per client on every layout pass.
    focus_border: Option<Window>,
    /// True while a pointer grab drives a move/resize. Crossings forwarded
    /// through handle() must not reselect a window under the dragged client.
    pointer_grabbed: bool,
    /// Keybind actions pressed while a pointer drag/resize is active. They are
    /// applied after the grab ends so they cannot interrupt the drag.
    deferred_actions: Vec<Action>,
    osd: Option<Osd>,
    /// Until this instant an EnterNotify must not change the selection. An
    /// explicit focus such as Alt+Tab warps the pointer, and that synthetic
    /// crossing can otherwise select a window stacked over the target.
    focus_hold_until: Instant,
    /// Keeps the Xlib connection that owns the themed cursor ids alive.
    _cursor_loader: CursorLoader,
    /// EWMH's _NET_SUPPORTING_WM_CHECK window. It is an unmapped child of the
    /// root, so the startup scan would adopt it as a client without this.
    supporting_wm_check: Window,
    /// Three-finger touchpad workspace swipes. `Libinput` is not Send/Sync, so
    /// it stays with the WM on the main thread, like C dwm's static context.
    touchpad_input: Option<Libinput>,
    touchpad_device: Option<Device>,
    /// Consecutive `libinput_dispatch()` failures. A readable fd plus a
    /// permanent dispatch error would otherwise spin the main loop at 100%.
    touchpad_failures: u32,
    swipe: SwipeState,
    pub restart: bool,
}

/// Spawn `child` in its own session, like dwm's `fork(); setsid(); exec()`.
///
/// `Command::spawn()` forks already, but without `setsid()` the app remains in
/// rwm's session and process group. Signals sent to that group (for example
/// when rwm is killed from its terminal) take the app down with it. `pre_exec`
/// runs in the forked child just before exec, where detaching is still safe.
pub fn spawn_command(mut child: Command) -> Result {
    unsafe {
        child.pre_exec(|| {
            libc::signal(libc::SIGCHLD, libc::SIG_DFL);
            if libc::setsid() == -1 {
                // A spawn() child is never a process-group leader, but keep a
                // process-group boundary even if setsid() fails somehow.
                if libc::setpgid(0, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = child.spawn()?;
    // Reap the detached child without blocking the WM event loop.
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Each argument (and every `Spawn` keybinding) is a shell command run in a
/// separate session so it outlives rwm.
pub fn spawn(cmd: &str) -> Result {
    let mut child = Command::new("sh");
    child.arg("-c").arg(cmd);
    spawn_command(child)
}

fn read_volume() -> Option<(i32, bool)> {
    let out = Command::new("pactl")
        .args(["get-sink-volume", "@DEFAULT_SINK@"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    // find first percentage like "42%"
    let mut percent = None;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'%' {
                if let Ok(v) = s[start..i].parse::<i32>() {
                    percent = Some(v.clamp(0, 150));
                    break;
                }
            }
        } else {
            i += 1;
        }
    }
    let percent = percent?;
    let mute_out = Command::new("pactl")
        .args(["get-sink-mute", "@DEFAULT_SINK@"])
        .output()
        .ok()?;
    let mute_s = String::from_utf8_lossy(&mute_out.stdout).to_ascii_lowercase();
    let muted = mute_s.contains("yes");
    Some((percent, muted))
}

fn read_brightness() -> Option<i32> {
    // Try `light -G` (returns float like 50.00)
    let out = Command::new("light").arg("-G").output().ok()?;
    if out.status.success() {
        let s = String::from_utf8_lossy(&out.stdout);
        let v: f32 = s.trim().parse().ok()?;
        return Some(v.round().clamp(0.0, 100.0) as i32);
    }
    None
}

/// Bar windows use the root visual and depth, like C dwm. `Drw` creates its
/// offscreen pixmap with the same visual so `XCopyArea` is a plain blit.
fn bar_visual(conn: &RustConnection, root: Window) -> Result<(u32, u8)> {
    let screen = conn
        .setup()
        .roots
        .iter()
        .find(|screen| screen.root == root)
        .ok_or("root screen not found")?;
    Ok((screen.root_visual, screen.root_depth))
}

/// dwm.c 17075-17097: find a 32-bit TrueColor visual whose XRender format has
/// an alpha mask, and create a colormap for it. Returns `(visual_id, depth,
/// colormap, visual)` or `None` when the server has no suitable ARGB visual, in
/// which case the center clock window falls back to the root visual and depth.
/// The `Visual` pointer stays valid for the lifetime of the Xlib display and is
/// needed to build the XRender picture used to paint the window.
fn bar_visual_argb(
    dpy: *mut xlib::Display,
    root: Window,
    screen: i32,
) -> Option<(u32, u8, u32, *mut xlib::Visual)> {
    unsafe {
        let mut template: xlib::XVisualInfo = std::mem::zeroed();
        template.screen = screen;
        template.depth = 32;
        template.class = xlib::TrueColor;
        let mut nvisuals = 0;
        let visuals = xlib::XGetVisualInfo(
            dpy,
            xlib::VisualScreenMask | xlib::VisualDepthMask | xlib::VisualClassMask,
            &mut template,
            &mut nvisuals,
        );
        if visuals.is_null() {
            return None;
        }
        let mut found = None;
        for i in 0..nvisuals as usize {
            let info = &*visuals.add(i);
            let format = xrender::XRenderFindVisualFormat(dpy, info.visual);
            if format.is_null()
                || (*format).type_ != xrender::PictTypeDirect
                || (*format).direct.alphaMask == 0
            {
                continue;
            }
            let colormap =
                xlib::XCreateColormap(dpy, root as xlib::Window, info.visual, xlib::AllocNone);
            if colormap == 0 {
                continue;
            }
            found = Some((
                info.visualid as u32,
                info.depth as u8,
                colormap as u32,
                info.visual,
            ));
            break;
        }
        xlib::XFree(visuals.cast());
        // x11rb creates the ARGB window on a *different* connection. Xlib
        // buffers XCreateColormap, so flush it before that connection can use
        // the id, otherwise the server answers CreateWindow with BadColor.
        xlib::XFlush(dpy);
        found
    }
}

fn now_clock() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

impl Wm {
    pub fn new(
        conn: RustConnection,
        root: Window,
        rects: Vec<Rect>,
        min_keycode: u8,
        max_keycode: u8,
    ) -> Result<Wm> {
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(
                // No POINTER_MOTION here: without an X grab rwm has nothing to
                // do with a bare-root move, and a high-rate mouse would wake the
                // WM for every event. ENTER_WINDOW is enough to learn that the
                // pointer moved onto another monitor's bare desktop. Drags receive
                // motion through the mask passed to grab_pointer(), and the
                // bar/popup windows select their own motion events.
                EventMask::SUBSTRUCTURE_REDIRECT
                    | EventMask::SUBSTRUCTURE_NOTIFY
                    | EventMask::ENTER_WINDOW
                    | EventMask::KEY_PRESS
                    | EventMask::PROPERTY_CHANGE
                    | EventMask::FOCUS_CHANGE,
            ),
        )?
        .check()?;

        let intern =
            |name: &[u8]| -> Result<u32> { Ok(conn.intern_atom(false, name)?.reply()?.atom) };
        let atoms = Atoms {
            wm_protocols: intern(b"WM_PROTOCOLS")?,
            wm_delete: intern(b"WM_DELETE_WINDOW")?,
            wm_take_focus: intern(b"WM_TAKE_FOCUS")?,
            wm_state: intern(b"WM_STATE")?,
            wm_change_state: intern(b"WM_CHANGE_STATE")?,
            wm_transient_for: intern(b"WM_TRANSIENT_FOR")?,
            net_wm_name: intern(b"_NET_WM_NAME")?,
            net_wm_icon: intern(b"_NET_WM_ICON")?,
            net_wm_pid: intern(b"_NET_WM_PID")?,
            net_wm_window_type: intern(b"_NET_WM_WINDOW_TYPE")?,
            net_wm_window_type_dialog: intern(b"_NET_WM_WINDOW_TYPE_DIALOG")?,
            net_wm_window_type_utility: intern(b"_NET_WM_WINDOW_TYPE_UTILITY")?,
            net_wm_window_type_toolbar: intern(b"_NET_WM_WINDOW_TYPE_TOOLBAR")?,
            net_wm_window_type_menu: intern(b"_NET_WM_WINDOW_TYPE_MENU")?,
            net_wm_window_type_dropdown_menu: intern(b"_NET_WM_WINDOW_TYPE_DROPDOWN_MENU")?,
            net_wm_window_type_popup_menu: intern(b"_NET_WM_WINDOW_TYPE_POPUP_MENU")?,
            net_wm_window_type_tooltip: intern(b"_NET_WM_WINDOW_TYPE_TOOLTIP")?,
            net_wm_window_type_notification: intern(b"_NET_WM_WINDOW_TYPE_NOTIFICATION")?,
            net_wm_window_type_splash: intern(b"_NET_WM_WINDOW_TYPE_SPLASH")?,
            net_wm_window_type_dock: intern(b"_NET_WM_WINDOW_TYPE_DOCK")?,
            net_wm_window_type_desktop: intern(b"_NET_WM_WINDOW_TYPE_DESKTOP")?,
            net_wm_state: intern(b"_NET_WM_STATE")?,
            net_wm_state_fullscreen: intern(b"_NET_WM_STATE_FULLSCREEN")?,
            net_wm_state_above: intern(b"_NET_WM_STATE_ABOVE")?,
            net_wm_state_below: intern(b"_NET_WM_STATE_BELOW")?,
            net_wm_state_modal: intern(b"_NET_WM_STATE_MODAL")?,
            net_wm_state_demands_attention: intern(b"_NET_WM_STATE_DEMANDS_ATTENTION")?,
            net_wm_state_hidden: intern(b"_NET_WM_STATE_HIDDEN")?,
            net_wm_state_sticky: intern(b"_NET_WM_STATE_STICKY")?,
            net_wm_state_skip_taskbar: intern(b"_NET_WM_STATE_SKIP_TASKBAR")?,
            net_wm_state_skip_pager: intern(b"_NET_WM_STATE_SKIP_PAGER")?,
            net_wm_state_maximized_vert: intern(b"_NET_WM_STATE_MAXIMIZED_VERT")?,
            net_wm_state_maximized_horz: intern(b"_NET_WM_STATE_MAXIMIZED_HORZ")?,
            net_active_window: intern(b"_NET_ACTIVE_WINDOW")?,
            net_client_list: intern(b"_NET_CLIENT_LIST")?,
            net_client_list_stacking: intern(b"_NET_CLIENT_LIST_STACKING")?,
            net_supported: intern(b"_NET_SUPPORTED")?,
            net_supporting_wm_check: intern(b"_NET_SUPPORTING_WM_CHECK")?,
            net_wm_desktop: intern(b"_NET_WM_DESKTOP")?,
            net_wm_allowed_actions: intern(b"_NET_WM_ALLOWED_ACTIONS")?,
            net_wm_ping: intern(b"_NET_WM_PING")?,
            net_close_window: intern(b"_NET_CLOSE_WINDOW")?,
            net_move_resize_window: intern(b"_NET_MOVERESIZE_WINDOW")?,
            net_request_frame_extents: intern(b"_NET_REQUEST_FRAME_EXTENTS")?,
            net_workarea: intern(b"_NET_WORKAREA")?,
            net_wm_strut: intern(b"_NET_WM_STRUT")?,
            net_wm_strut_partial: intern(b"_NET_WM_STRUT_PARTIAL")?,
            net_showing_desktop: intern(b"_NET_SHOWING_DESKTOP")?,
            net_number_of_desktops: intern(b"_NET_NUMBER_OF_DESKTOPS")?,
            net_current_desktop: intern(b"_NET_CURRENT_DESKTOP")?,
            net_desktop_names: intern(b"_NET_DESKTOP_NAMES")?,
            utf8_string: intern(b"UTF8_STRING")?,
            motif_wm_hints: intern(b"_MOTIF_WM_HINTS")?,
            no_animation: intern(b"_NO_ANIMATION")?,
            rwm_monitor: intern(b"_RWM_MONITOR")?,
            wm_role: intern(b"WM_WINDOW_ROLE")?,
            manager: intern(b"MANAGER")?,
            net_system_tray_opcode: intern(b"_NET_SYSTEM_TRAY_OPCODE")?,
            net_system_tray_orientation: intern(b"_NET_SYSTEM_TRAY_ORIENTATION")?,
            net_system_tray_visual: intern(b"_NET_SYSTEM_TRAY_VISUAL")?,
            xembed: intern(b"_XEMBED")?,
            xembed_info: intern(b"_XEMBED_INFO")?,
            targets: intern(b"TARGETS")?,
        };

        let (visual_id, depth) = bar_visual(&conn, root)?;

        let mut monitors = Vec::new();
        for rect in rects {
            monitors.push(Monitor {
                wx: rect.x,
                wy: rect.y,
                ww: rect.w as i32,
                wh: rect.h as i32,
                by: 0,
                rect,
                tree: None,
                gaps: Gaps {
                    oh: config::GAPPOH,
                    ov: config::GAPPOV,
                    ih: config::GAPPIH,
                    iv: config::GAPPIV,
                },
                tagset: [1, 1],
                seltags: 0,
                curtag: 1,
                prevtag: 1,
                showbar: true,
                showbars: [true; TAGS + 1],
                sel: None,
                barwin: 0,
                bartitlewin: 0,
                barkbwin: 0,
                barcenterwin: 0,
                barclockwin: 0,
                barrightwin: 0,
                mpris_markerwin: 0,
                finder_markerwin: 0,
                colormap: 0,
                finder_marker_stacked: Cell::new(false),
                finder_marker_pos: Cell::new(None),
                finder_stacked: Cell::new(false),
                dock: crate::dock::DockPane::default(),
            });
        }

        let keys = keys::bindings();
        let count = (max_keycode - min_keycode + 1) as usize;
        let map = conn
            .get_keyboard_mapping(min_keycode, count as u8)?
            .reply()?;
        let per = map.keysyms_per_keycode as usize;
        let keysyms = (0..count).map(|i| map.keysyms[i * per]).collect();

        let mpris_rx = crate::mpris::start_monitor();
        let mpris = crate::mpris::Snapshot::default();
        let dim = crate::dim::DimGuard::new();
        let yt_rx = crate::rwm_bridge::start_monitor();
        let yt = crate::rwm_bridge::YoutubeState::default();
        let notification_handle = match crate::notification::start_service() {
            Ok(handle) => handle,
            Err(err) => {
                eprintln!("rwm: notification service unavailable: {err}");
                None
            }
        };
        let mut status = crate::status::StatusSampler::new();
        let bar_status = status.sample_with_mpris(Some(&mpris));
        let cursor_loader = CursorLoader::open()?;
        let resize_cursors = create_resize_cursors(&cursor_loader);
        let tag_cursor = cursor_loader.load("pointer");
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().cursor(cursor_loader.load("left_ptr")),
        )?;
        // Fonts, cursors and every bar pixel use this one Xlib connection, the
        // same way C dwm shares a single `Display *dpy` for all drawing.
        let dpy = cursor_loader.display();
        let screen = cursor_loader.screen();
        // Discover the ARGB visual on the Xlib display, like dwm's setup block.
        // It is used only by the center clock window; everything else keeps
        // the root visual selected by `bar_visual` above.
        let (finder_argb_visual, finder_argb_depth, finder_argb_colormap, finder_argb_visual_ptr) =
            if config::FINDER_ARGB {
                bar_visual_argb(dpy, root, screen).unwrap_or((0, 0, 0, std::ptr::null_mut()))
            } else {
                (0, 0, 0, std::ptr::null_mut())
            };
        let metrics = Metrics::new(dpy, screen)?;
        let drw = Drw::new(dpy, screen, root as x11::xlib::Window)?;
        // Render the clock text on the ARGB visual so the overlay window can
        // have no background of its own. With no ARGB visual the clock falls
        // back to the opaque `Drw::clock_text` path in `draw_clock`.
        let clock_drw = if finder_argb_visual != 0 && !finder_argb_visual_ptr.is_null() {
            Drw::with_visual(
                dpy,
                screen,
                root as x11::xlib::Window,
                finder_argb_visual_ptr,
                finder_argb_colormap as u64,
                finder_argb_depth as u32,
            )
            .ok()
        } else {
            None
        };
        // The clock text gets the same optimized GL glyph path as Finder and
        // the clipboard. Without an ARGB visual the existing Xft/XRender
        // overlay remains the fallback, so the window still appears.
        let clock_gl = if clock_drw.is_some() && !finder_argb_visual_ptr.is_null() {
            match ClockGl::new(dpy, screen, finder_argb_visual_ptr) {
                Ok(gl) => Some(gl),
                Err(err) => {
                    eprintln!("rwm: clock GL text unavailable: {err}");
                    None
                }
            }
        } else {
            None
        };
        // The dock's rounded pill and scaled icons are drawn on the ARGB
        // visual when possible. A second root-visual context keeps the same
        // draw code working on servers without one.
        let (dock_drw, dock_argb) = if finder_argb_visual != 0 && !finder_argb_visual_ptr.is_null()
        {
            match Drw::with_visual(
                dpy,
                screen,
                root as x11::xlib::Window,
                finder_argb_visual_ptr,
                finder_argb_colormap as u64,
                finder_argb_depth as u32,
            ) {
                Ok(drw) => (drw, true),
                Err(_) => (Drw::new(dpy, screen, root as x11::xlib::Window)?, false),
            }
        } else {
            (Drw::new(dpy, screen, root as x11::xlib::Window)?, false)
        };
        let mut clipboard = crate::clipboard::Clipboard::new(&conn, root)?;
        if let Err(err) = clipboard.prepare(
            dpy,
            screen,
            root as x11::xlib::Window,
            finder_argb_visual_ptr,
            finder_argb_colormap as u64,
            finder_argb_depth as u32,
        ) {
            eprintln!("rwm: clipboard GL unavailable: {err}");
        }
        let clock_level = if config::CLOCK_ANIMATE {
            Some(crate::sound::start())
        } else {
            None
        };
        let monitor_count = monitors.len();
        // Select the monitor under the pointer at launch, as every later pointer
        // crossing does. Otherwise `selmon` stays 0 until the mouse moves, and
        // the bar sections light on the wrong monitor at first open.
        let pointer = conn.query_pointer(root)?.reply()?;
        let start_mon = monitors
            .iter()
            .position(|m| {
                m.rect
                    .contains(pointer.root_x as i32, pointer.root_y as i32)
            })
            .unwrap_or(0);
        // Use the root visual for the tray. An ARGB visual would look nicer,
        // but already-running apps (Discord included) create their icon
        // windows on the 24-bit root visual and XReparentWindow rejects a
        // depth mismatch.
        let (tray_visual, tray_depth) = (visual_id, depth);
        let tray = crate::tray::Tray::new(
            &conn,
            root,
            crate::tray::Atoms {
                manager: atoms.manager,
                opcode: atoms.net_system_tray_opcode,
                orientation: atoms.net_system_tray_orientation,
                visual: atoms.net_system_tray_visual,
                xembed: atoms.xembed,
                xembed_info: atoms.xembed_info,
                targets: atoms.targets,
            },
            cursor_loader.screen(),
            tray_visual,
            tray_depth,
            BAR_BACKGROUND_PIXEL,
        )?;
        // Watch button presses on the *tray* window, not the root. Core
        // ButtonPress is exclusive per window: an icon that selects it for its
        // own menu stops the event from reaching the WM. XI2 has no such
        // restriction, so a press here still tells us the user clicked the
        // tray without stealing the app's click. Older servers without XI2
        // simply lose this one heuristic; transient_for and window type still
        // identify most menus.
        //
        // Selecting on the root instead breaks every other bar click on
        // servers that dedup the two forms across the ancestor chain: yserver
        // shadow-drops a client's core copy whenever that client also receives
        // the master XI2 copy higher up, so the bar/dock/notification presses
        // never arrived. The tray is the only place this heuristic needs
        // presses, and its window is a sibling of the bar windows, so the
        // selection cannot shadow their core events.
        if TRAY_MENUS_ABOVE_BAR
            && conn
                .xinput_xi_query_version(2, 0)
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some()
        {
            let _ = conn.xinput_xi_select_events(
                tray.window,
                &[xinput::EventMask {
                    deviceid: 0,
                    mask: vec![xinput::XIEventMask::BUTTON_PRESS],
                }],
            );
        }
        let mut wm = Wm {
            conn,
            root,
            monitors,
            clients: Vec::new(),
            client_index: RefCell::new(HashMap::new()),
            stack_seq: 0,
            iconified_stack: Vec::new(),
            client_maps: RefCell::new(HashMap::new()),
            selmon: start_mon,
            keys,
            keysyms,
            min_keycode,
            max_keycode,
            window_keys: WindowKeyState::new(),
            atoms,
            metrics,
            drw,
            clock_drw,
            dock_drw,
            dock_argb,
            dock_icon_cache: RefCell::new(HashMap::new()),
            dock_pinned: RefCell::new(
                (0..config::DOCK_APPS.len())
                    .map(|_| PinnedRuntime {
                        desc: None,
                        desc_tried: false,
                        icon: None,
                        icon_tried: false,
                    })
                    .collect(),
            ),
            dock_placeholder: RefCell::new(None),
            dock_dirty: true,
            dock_drawn: RefCell::new(HashMap::new()),
            clock_gl,
            clock_drawn: RefCell::new(HashMap::new()),
            visual_id,
            depth,
            finder_argb_visual,
            finder_argb_depth,
            finder_argb_colormap,
            finder_argb_visual_ptr,
            clock: now_clock(),
            clock_text_roll: None,
            clock_level,
            clock_gain_left: 1.0,
            clock_gain_right: 1.0,
            clock_anim_last: Instant::now() - BAR_TICK,
            clock_extra_left: 0,
            clock_extra_right: 0,
            tray,
            tray_menus: RefCell::new(Vec::new()),
            popup_windows: RefCell::new(Vec::new()),
            overlay_windows: RefCell::new(Vec::new()),
            tray_click: RefCell::new(None),
            bar_status,
            kbstr: "us".to_string(),
            bar_dirty: true,
            bar_suspended: false,
            force_windows: RefCell::new(HashSet::new()),
            bar_mapped: RefCell::new(HashSet::new()),
            bar_drawn: RefCell::new(HashMap::new()),
            center_shown: RefCell::new(vec![false; monitor_count]),
            name_cache: RefCell::new(HashMap::new()),
            icon_cache: RefCell::new(HashMap::new()),
            icon_seq: Cell::new(0),
            geom_cache: RefCell::new(HashMap::new()),
            mapped_zones: RefCell::new(HashSet::new()),
            status,
            mpris_rx,
            mpris,
            dim,
            yt_rx,
            yt,
            yt_last_seen: None,
            pip_open_requested: HashSet::new(),
            pip_close_on_map: HashSet::new(),
            pip_owner: HashMap::new(),
            mpris_scroll_text: String::new(),
            last_progress: None,
            mpris_scroll_px: 0,
            mpris_scroll_next: Instant::now(),
            mpris_hovered: false,
            mpris_marker_hovered: false,
            mpris_volume_drag: false,
            mpris_volume_pending: None,
            mpris_volume_last_sent_at: None,
            mpris_marker_rect: None,
            mpris_bar_raised: RefCell::new(vec![false; monitor_count]),
            xkb_event_base: 0,
            gaps_enabled: true,
            resize_cursors,
            tag_cursor,
            finder: Finder::new(),
            clipboard,
            clipboard_grabbed: false,
            clipboard_saved_focus: NONE,
            clipboard_hand_cursor: false,
            notification: crate::notification::NotificationManager::new(notification_handle),
            notification_fullscreen: false,
            notification_center_active_last: false,
            notification_force: Cell::new(false),
            center_kind: RefCell::new(vec![CenterKind::Dwm; monitor_count]),
            finder_grabbed: false,
            finder_saved_focus: None,
            intended_focus: None,
            focus_border: None,
            pointer_grabbed: false,
            deferred_actions: Vec::new(),
            focus_hold_until: Instant::now(),
            osd: None,
            _cursor_loader: cursor_loader,
            supporting_wm_check: NONE,
            touchpad_input: None,
            touchpad_device: None,
            touchpad_failures: 0,
            swipe: SwipeState::default(),
            restart: false,
        };
        // Initialize the notification GL state before the first D-Bus event.
        // Popup geometry comes from measured GL text, so a lazy init would size
        // the first notification to the 1px placeholder and never grow it.
        if !finder_argb_visual_ptr.is_null() {
            if let Err(err) = wm.notification.prepare(dpy, screen, finder_argb_visual_ptr) {
                eprintln!("rwm: notification GL unavailable: {err}");
            }
        }
        wm.tray.claim(&wm.conn, wm.root)?;
        wm.set_bar_window_class(wm.tray.window)?;
        wm.conn.change_property32(
            PropMode::REPLACE,
            root,
            wm.atoms.net_number_of_desktops,
            AtomEnum::CARDINAL,
            &[TAG_COUNT],
        )?;
        wm.update_current_desktop(wm.tags_of(0))?;
        wm.update_bars()?;
        wm.arrange()?;
        wm.grab_keys(max_keycode)?;
        wm.init_xkb();
        wm.init_randr();
        wm.setup_ewmh()?;
        wm.init_touchpad();
        // Apps that started before this WM (or before the last restart) do not
        // resend their one-shot dock request. Adopt their XEMBED windows now,
        // before the normal client scan can mistake them for clients.
        let scanned = wm.tray.scan_existing(&wm.conn, wm.root)?;
        if scanned > 0 {
            wm.relayout_tray()?;
        }
        wm.scan_existing_windows()?;
        wm.conn.flush()?;
        Ok(wm)
    }

    /// Listen for RandR screen and monitor changes so monitor geometry can be
    /// reinitialized when resolution or layout changes (e.g. via xrandr).
    fn init_randr(&self) {
        let _ = randr::select_input(
            &self.conn,
            self.root,
            randr::NotifyMask::SCREEN_CHANGE
                | randr::NotifyMask::CRTC_CHANGE
                | randr::NotifyMask::OUTPUT_CHANGE,
        );
    }

    /// dwm's setup block: select Xkb StateNotify and read the layout once.
    fn init_xkb(&mut self) {
        // Xlib calls XkbUseExtension automatically during XOpenDisplay. x11rb
        // does not, and without that negotiation XKB requests fail with Access.
        let supported = self
            .conn
            .xkb_use_extension(1, 0)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|r| r.supported);
        if !supported {
            return;
        }
        // The XKB extension registers itself as "XKEYBOARD". Querying "XKB"
        // returns present=0 on this server, which made us skip event selection
        // entirely, so group-only switches never reached the bar.
        let (present, first_event) = self
            .conn
            .query_extension(xkb::X11_EXTENSION_NAME.as_bytes())
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| (r.present, r.first_event))
            .unwrap_or((false, 0));
        if !present {
            return;
        }
        let group_parts = u16::from(xkb::StatePart::GROUP_STATE)
            | u16::from(xkb::StatePart::GROUP_BASE)
            | u16::from(xkb::StatePart::GROUP_LATCH)
            | u16::from(xkb::StatePart::GROUP_LOCK);
        let aux = xkb::SelectEventsAux::new().state_notify(xkb::SelectEventsAuxStateNotify {
            affect_state: xkb::StatePart::from(group_parts),
            state_details: xkb::StatePart::from(group_parts),
        });
        let selected = match self.conn.xkb_select_events(
            xkb::ID::USE_CORE_KBD.into(),
            xkb::EventType::default(),
            // x11rb derives `affect_which` from `details`. Passing
            // STATE_NOTIFY here too means "select all details", which
            // conflicts with the per-event details in `aux` and panics
            // while serializing.
            xkb::EventType::default(),
            xkb::MapPart::default(),
            xkb::MapPart::default(),
            &aux,
        ) {
            Ok(cookie) => cookie.check().is_ok(),
            Err(_) => false,
        };
        if selected {
            self.xkb_event_base = first_event;
        }
        self.update_kb();
    }

    fn update_kb(&mut self) {
        let atom = self
            .conn
            .intern_atom(true, b"_XKB_RULES_NAMES")
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.atom)
            .unwrap_or(NONE);
        if atom != NONE {
            let prop = self
                .conn
                .get_property(false, self.root, atom, AtomEnum::STRING, 0, 1024)
                .ok()
                .and_then(|c| c.reply().ok())
                .filter(|r| r.format == 8 && !r.value.is_empty());
            if let Some(r) = prop {
                // rules\0model\0layout\0variant\0options
                let bytes = &r.value;
                let mut p = 0;
                let mut entry = 0;
                let mut layout_start = None;
                while p < bytes.len() && bytes[p] != 0 && entry < 3 {
                    if entry == 2 {
                        layout_start = Some(p);
                        break;
                    }
                    while p < bytes.len() && bytes[p] != 0 {
                        p += 1;
                    }
                    p += 1;
                    entry += 1;
                }
                if let Some(start) = layout_start {
                    let end = bytes[start..]
                        .iter()
                        .position(|&b| b == 0)
                        .map(|n| start + n)
                        .unwrap_or(bytes.len());
                    let layouts = String::from_utf8_lossy(&bytes[start..end]).into_owned();
                    let group = self
                        .conn
                        .xkb_get_state(xkb::ID::USE_CORE_KBD.into())
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .map(|r| u8::from(r.group) as usize)
                        .unwrap_or(0);
                    if let Some(token) = layouts.split(',').nth(group)
                        && token.len() < 16
                    {
                        self.kbstr = token.to_string();
                    }
                }
            }
        }
        if self.kbstr.is_empty() {
            self.kbstr = "us".to_string();
        }
    }

    fn setup_ewmh(&mut self) -> Result {
        // _NET_SUPPORTING_WM_CHECK
        let check_win = self.conn.generate_id()?;
        self.conn.create_window(
            self.depth,
            check_win,
            self.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            self.visual_id,
            &CreateWindowAux::new(),
        )?;
        self.conn.change_property32(
            PropMode::REPLACE,
            check_win,
            self.atoms.net_supporting_wm_check,
            AtomEnum::WINDOW,
            &[check_win],
        )?;
        self.conn.change_property8(
            PropMode::REPLACE,
            check_win,
            AtomEnum::WM_NAME,
            self.atoms.utf8_string,
            b"rwm",
        )?;
        self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms.net_supporting_wm_check,
            AtomEnum::WINDOW,
            &[check_win],
        )?;
        self.supporting_wm_check = check_win;
        // _NET_SUPPORTED (advertise a subset we care about)
        let supported = [
            self.atoms.net_supported,
            self.atoms.net_supporting_wm_check,
            self.atoms.net_client_list,
            self.atoms.net_client_list_stacking,
            self.atoms.net_active_window,
            self.atoms.net_wm_name,
            self.atoms.net_wm_window_type,
            self.atoms.net_wm_state,
            self.atoms.net_wm_state_fullscreen,
            self.atoms.net_wm_state_maximized_vert,
            self.atoms.net_wm_state_maximized_horz,
            self.atoms.net_wm_desktop,
            self.atoms.net_current_desktop,
            self.atoms.net_number_of_desktops,
            self.atoms.net_workarea,
            self.atoms.net_close_window,
        ];
        self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms.net_supported,
            AtomEnum::ATOM,
            &supported,
        )?;
        Ok(())
    }

    fn grab_keys(&self, max_keycode: u8) -> Result {
        self.conn.ungrab_key(0u8, self.root, ModMask::ANY)?;
        for key in &self.keys {
            for kc in self.min_keycode..=max_keycode {
                let sym = self.keysyms[(kc - self.min_keycode) as usize];
                if sym != key.keysym {
                    continue;
                }
                for extra in [0, LOCK_MASK, MOD2_MASK, LOCK_MASK | MOD2_MASK] {
                    self.conn.grab_key(
                        true,
                        self.root,
                        ModMask::from(key.mods | extra),
                        kc,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn refresh_keysyms(&mut self) -> Result {
        let count = (self.max_keycode - self.min_keycode + 1) as usize;
        let map = self
            .conn
            .get_keyboard_mapping(self.min_keycode, count as u8)?
            .reply()?;
        let per = map.keysyms_per_keycode as usize;
        self.keysyms = (0..count)
            .map(|i| map.keysyms.get(i * per).copied().unwrap_or(0))
            .collect();
        self.grab_keys(self.max_keycode)?;
        self.conn.flush()?;
        self.refresh_xlib_keymap();
        Ok(())
    }

    /// `event_keysym()` uses the Xlib Display from `Drw`. Xlib caches the
    /// keyboard mapping, so a live `setxkbmap` would leave it translating with
    /// the old US table even though x11rb and the bar see the new layout.
    fn refresh_xlib_keymap(&self) {
        let dpy = self.drw.dpy();
        if dpy.is_null() {
            return;
        }
        let mut event: xlib::XMappingEvent = unsafe { std::mem::zeroed() };
        event.type_ = xlib::MappingNotify;
        event.display = dpy;
        event.request = xlib::MappingKeyboard;
        event.first_keycode = self.min_keycode as i32;
        event.count = (self.max_keycode - self.min_keycode + 1) as i32;
        unsafe {
            xlib::XRefreshKeyboardMapping(&mut event);
        }
    }

    /// Keysym for a key press in the layout the user is actually typing in.
    ///
    /// `keysyms` caches the first keysym of each keycode (group 0), which is
    /// what WM bindings are grabbed with. An XKB group switch does not emit a
    /// core MappingNotify, so that cache stays US even when the rest of the
    /// system has switched to Thai. Text input has to follow the group carried
    /// in the event state instead, or Finder and notification fields keep
    /// typing English while every other app accepts Thai.
    fn event_keysym(&self, e: &KeyPressEvent) -> u32 {
        let dpy = self.drw.dpy();
        if !dpy.is_null() {
            let mut consumed: c_uint = 0;
            let mut sym: c_ulong = 0;
            // XLookupKeysym ignores the group bits in the event state (its
            // index selects group 0/1), which is exactly why Finder stayed in
            // English. XkbLookupKeySym translates keycode + full event state,
            // so the active group is honoured.
            let ok = unsafe {
                xlib::XkbLookupKeySym(dpy, e.detail, u32::from(e.state), &mut consumed, &mut sym)
            };
            if ok != 0 && sym != 0 {
                return sym as u32;
            }
        }
        self.keysyms
            .get(usize::from(e.detail.saturating_sub(self.min_keycode)))
            .copied()
            .unwrap_or(0)
    }

    /// Adopt existing top-level windows (startup scan).
    ///
    /// Map state must not be used as a filter here: the previous WM unmaps
    /// windows on workspaces other than the one it was showing, so those
    /// clients would never be registered and would stay unmapped forever even
    /// after switching to their workspace. Adopt every non-override-redirect
    /// child and keep the workspace recorded in `_NET_WM_DESKTOP` so hidden
    /// clients stay hidden until their workspace is selected.
    fn scan_existing_windows(&mut self) -> Result {
        let reply = match self.conn.query_tree(self.root) {
            Ok(c) => match c.reply() {
                Ok(r) => r,
                Err(_) => return Ok(()),
            },
            Err(_) => return Ok(()),
        };
        // Collect our own windows to avoid managing them. The EWMH check window
        // is not override-redirect and not mapped, so it needs an explicit entry.
        let mut ours = std::collections::HashSet::new();
        for m in &self.monitors {
            ours.insert(m.barwin);
            ours.insert(m.bartitlewin);
            ours.insert(m.barcenterwin);
            ours.insert(m.barclockwin);
            ours.insert(m.barkbwin);
            ours.insert(m.barrightwin);
            ours.insert(m.mpris_markerwin);
            ours.insert(m.finder_markerwin);
            ours.insert(m.dock.trigger);
            ours.insert(m.dock.bg);
            ours.insert(m.dock.icons);
        }
        ours.insert(self.supporting_wm_check);
        ours.insert(self.tray.window);
        // A previous WM that does not publish _NET_WM_DESKTOP (vanilla dwm is
        // one) leaves hidden windows with no record of their workspace. Keep
        // them off the workspace selected now instead of dumping them all
        // there; the next tag is an arbitrary but stable landing place where
        // they can be found and mapped later.
        let pointer = self
            .conn
            .query_pointer(self.root)
            .ok()
            .and_then(|c| c.reply().ok());
        let mi = pointer
            .map(|p| self.monitor_at(p.root_x as i32, p.root_y as i32))
            .unwrap_or(self.selmon);
        let cur = self.tags_of(mi);
        let offscreen_tags = if cur.count_ones() == 1 {
            let next = (cur.trailing_zeros() as usize + 1) % TAG_COUNT as usize;
            1u32 << next
        } else {
            1u32 << 1
        };
        for &win in &reply.children {
            if ours.contains(&win) || self.is_managed(win) {
                continue;
            }
            let attrs = match self.conn.get_window_attributes(win) {
                Ok(c) => match c.reply() {
                    Ok(a) => a,
                    Err(_) => continue,
                },
                Err(_) => continue,
            };
            if attrs.override_redirect || attrs.class == WindowClass::INPUT_ONLY {
                continue;
            }
            if self.should_ignore_window(win) {
                let _ = self.conn.configure_window(
                    win,
                    &x11rb::protocol::xproto::ConfigureWindowAux::new().border_width(0),
                );
                continue;
            }
            let hidden = attrs.map_state != x11rb::protocol::xproto::MapState::VIEWABLE;
            let tags = self
                .read_net_wm_desktop(win)
                .and_then(Self::desktop_to_tags)
                .or_else(|| hidden.then_some(offscreen_tags));
            let initial_mon = self
                .read_rwm_monitor(win)
                .and_then(|r| self.monitor_for_saved_rect(r));
            let _ = self.manage_on(win, tags, initial_mon);
        }
        Ok(())
    }

    fn grab_buttons(&self, win: Window) -> Result {
        self.conn
            .ungrab_button(ButtonIndex::ANY, win, ModMask::ANY)?;
        for button in [ButtonIndex::M1, ButtonIndex::M3] {
            for extra in [0, LOCK_MASK, MOD2_MASK, LOCK_MASK | MOD2_MASK] {
                self.conn.grab_button(
                    false,
                    win,
                    EventMask::BUTTON_PRESS,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    NONE,
                    NONE,
                    button,
                    ModMask::from(MOD_4 | extra),
                )?;
            }
        }
        Ok(())
    }

    /// Keep Escape from reaching the browser's built-in PiP close handler.
    /// The WM intentionally consumes the key without taking any action.
    fn grab_pip_escape(&self, win: Window) -> Result {
        if !self
            .client_index_of(win)
            .is_some_and(|idx| self.clients[idx].pip_wallpaper)
        {
            return Ok(());
        }
        for kc in self.min_keycode..=self.max_keycode {
            if self
                .keysyms
                .get((kc - self.min_keycode) as usize)
                .copied()
                == Some(XK_Escape)
            {
                for extra in [0, LOCK_MASK, MOD2_MASK, LOCK_MASK | MOD2_MASK] {
                    self.conn.grab_key(
                        false,
                        win,
                        ModMask::from(extra),
                        kc,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn resize_cursor(&self, edges: Option<(bool, bool, bool, bool)>) -> u32 {
        let rc = self.resize_cursors;
        match edges {
            Some((true, _, true, _)) => rc.top_left,
            Some((_, true, _, true)) => rc.bottom_right,
            Some((_, true, true, _)) => rc.top_right,
            Some((true, _, _, true)) => rc.bottom_left,
            Some((true, _, _, _)) | Some((_, true, _, _)) => rc.horizontal,
            Some((_, _, true, _)) | Some((_, _, _, true)) => rc.vertical,
            _ => NONE,
        }
    }

    /// dwm's `updatecurrentdesktop()`: the index of the first selected tag.
    fn update_current_desktop(&self, tagset: u32) -> Result {
        let idx = (0..TAG_COUNT).find(|i| tagset & (1 << i) != 0).unwrap_or(0);
        self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms.net_current_desktop,
            AtomEnum::CARDINAL,
            &[idx],
        )?;
        Ok(())
    }

    fn tags_of(&self, mi: usize) -> u32 {
        let m = &self.monitors[mi];
        m.tagset[m.seltags]
    }

    /// A client counts as visible only when its tags are selected and it is not
    /// iconified. Iconified clients keep their tree leaf, client-list entry and
    /// geometry, but take no tile, cannot be focused and stay unmapped.
    /// Sticky windows are visible on all tags (like live wallpaper).
    fn is_visible(&self, c: &Client) -> bool {
        policy_is_visible(c.sticky, c.tags, self.tags_of(c.mon), c.hidden)
    }

    /// Visible windows on `mi` in stack order, like dwm's `ISVISIBLE` walk.
    fn stack_order(&self, mi: usize) -> Vec<Window> {
        self.clients
            .iter()
            .filter(|c| c.mon == mi && !c.pip_wallpaper && self.is_visible(c))
            .map(|c| c.win)
            .collect()
    }

    /// Hand out the next stacking token. Called when a client is adopted or
    /// changes floating/fullscreen state, so the token records when it last
    /// asked to be on top rather than just when it was created.
    fn next_stack_seq(&mut self) -> u64 {
        self.stack_seq = self.stack_seq.wrapping_add(1);
        self.stack_seq
    }

    /// All visible fullscreen clients on `mi`, newest first: `clients` is
    /// newest-first because adoption inserts at index 0. `apply_layout()` keeps
    /// every one of them mapped and covers the monitor with each, so a new
    /// fullscreen window sits above an older one instead of unmapping it.
    fn fullscreen_windows(&self, mi: usize) -> Vec<(usize, Window)> {
        // Build a parallel ClientState slice with pre-computed visibility
        let client_count = self.clients.len();
        let mut states = Vec::with_capacity(client_count);
        let mut visibilities = Vec::with_capacity(client_count);
        for c in &self.clients {
            states.push(crate::core::policy::ClientState {
                win: c.win as u64,
                mon: c.mon,
                pip_wallpaper: c.pip_wallpaper,
                fullscreen: c.fullscreen,
            });
            visibilities.push(policy_is_visible(c.sticky, c.tags, self.tags_of(c.mon), c.hidden));
        }
        let results: Vec<(usize, u64)> = fullscreen_windows_on_monitor(&states, mi, |idx, _s| {
            visibilities[idx]
        });
        // Map back to (index, Window) using the index from policy result
        results.into_iter().map(|(idx, _)| (idx, self.clients[idx].win)).collect()
    }

    /// Whether `win` may be mapped while `fs_owner` owns its monitor. Every
    /// fullscreen client stays mapped (they form a stack, newest on top).
    /// All other clients, including floating overlays and PiP wallpaper, stay
    /// unmapped until fullscreen ends.
    fn map_allowed(
        win: Window,
        _floating: bool,
        fullscreen: bool,
        _fs_hidden: bool,
        fs_owner: Option<Window>,
    ) -> bool {
        policy_map_allowed(fullscreen, fs_owner.map(|o| o as u64), win as u64)
    }

    fn is_managed(&self, win: Window) -> bool {
        self.client_index.borrow().contains_key(&win)
    }

    /// Index of `win` in `clients`, from the maintained window map.
    fn client_index_of(&self, win: Window) -> Option<usize> {
        self.client_index.borrow().get(&win).copied()
    }

    /// Rebuild the `win -> index` map after `clients` was reordered.
    fn rebuild_client_index(&self) {
        let mut index = self.client_index.borrow_mut();
        index.clear();
        index.reserve(self.clients.len());
        for (i, c) in self.clients.iter().enumerate() {
            index.insert(c.win, i);
        }
    }

    /// Debug-only consistency check for the index. Called after the mutation
    /// points settled, so a missed reorder is caught by the test suite.
    #[cfg(debug_assertions)]
    fn assert_client_index(&self) {
        let index = self.client_index.borrow();
        debug_assert_eq!(index.len(), self.clients.len());
        for (i, c) in self.clients.iter().enumerate() {
            debug_assert_eq!(index.get(&c.win), Some(&i));
        }
    }

    fn bar_h(&self) -> i32 {
        self.metrics.bar_height()
    }

    /// dwm's `updatesystrayicongeom()`: icons fill `bh - vertpadbar` vertically.
    fn tray_icon_size(&self) -> i32 {
        (self.bar_h() - VERTPADBAR).clamp(TRAY_ICON_MIN, TRAY_ICON_MAX)
    }

    /// Only the selected monitor shows the single system tray, so only its
    /// status section is pushed left to make room for it.
    fn tray_width(&self, mi: usize) -> i32 {
        if mi == self.selmon {
            self.tray.width(self.tray_icon_size(), SYSTRAY_SPACING)
        } else {
            0
        }
    }

    fn tray_x(&self, mi: usize) -> i32 {
        let m = &self.monitors[mi];
        let bar_right = if FLOATBAR {
            m.wx + m.ww - m.gaps.ov
        } else {
            m.wx + m.ww
        };
        bar_right - self.tray_width(mi)
    }

    fn is_tray_icon(&self, win: Window) -> bool {
        self.tray.contains(win)
    }

    fn relayout_tray(&mut self) -> Result {
        let size = self.tray_icon_size();
        self.tray
            .layout(&self.conn, size, SYSTRAY_SPACING, self.bar_h())?;
        self.conn.flush()?;
        self.bar_dirty = true;
        Ok(())
    }

    #[allow(dead_code)]
    fn dock_tray_icon(&mut self, win: Window) -> Result {
        if self.tray.dock(&self.conn, win)? {
            self.relayout_tray()?;
        }
        Ok(())
    }

    /// A ButtonPress on an icon (or on the empty tray) marks the short window
    /// in which windows mapped by that app are treated as its menus. Selecting
    /// ButtonPress on the icons in `Tray::dock` is what makes these events
    /// visible; the app still receives the very same click.
    fn record_tray_click(&self, icon: Window) {
        if TRAY_MENUS_ABOVE_BAR {
            *self.tray_click.borrow_mut() = Some(TrayClick {
                at: Instant::now(),
                class: if icon != 0 {
                    self.read_wm_class(icon)
                } else {
                    None
                },
            });
        }
    }

    /// Is this root coordinate inside the selected monitor's tray cell? The
    /// tray is only mapped on `selmon`, so other monitors have zero width.
    fn pointer_in_tray(&self, x: i32, y: i32) -> bool {
        let mi = self.selmon;
        let tw = self.tray_width(mi);
        let tx = self.tray_x(mi);
        let ty = self.monitors[mi].by;
        tw > 0 && x >= tx && x < tx + tw && y >= ty && y < ty + self.bar_h()
    }

    /// Is `win` a menu or window opened from a tray icon?
    ///
    /// The reliable hints are checked first: a `WM_TRANSIENT_FOR` pointing at
    /// an icon, or a menu parented by the icon or the tray container. Toolkits
    /// that set neither are caught by the popup window type or by the class of
    /// the icon that was just clicked, within a short grace period.
    fn is_tray_menu(&self, win: Window) -> bool {
        if !TRAY_MENUS_ABOVE_BAR
            || win == 0
            || win == self.tray.window
            || self.is_tray_icon(win)
            || self.tray_menus.borrow().contains(&win)
        {
            return false;
        }
        let menus = self.tray_menus.borrow();
        if self
            .read_transient_for(win)
            .is_some_and(|p| self.is_tray_icon(p) || p == self.tray.window || menus.contains(&p))
        {
            return true;
        }
        let parent = self
            .conn
            .query_tree(win)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.parent);
        let popup = is_popup_win_type(self.read_win_type(win));
        if parent == Some(self.tray.window) {
            return true;
        }
        // A submenu is commonly transient for, or parented by, the menu that
        // opened it rather than by the icon. Follow tracked menus here too.
        if parent.is_some_and(|p| (self.is_tray_icon(p) || menus.contains(&p)) && popup) {
            return true;
        }
        drop(menus);
        let click_borrow = self.tray_click.borrow();
        let Some(click) = click_borrow.as_ref() else {
            return false;
        };
        if click.at.elapsed() > TRAY_MENU_GRACE || parent != Some(self.root) {
            return false;
        }
        // Only top-level windows are adopted by the class heuristic; an icon's
        // own drawing children are not menus and must never be reparented.
        popup
            || match (&click.class, self.read_wm_class(win)) {
                (Some(a), Some(b)) => *a == b,
                _ => false,
            }
    }

    /// Remember a tray menu and put it on top of the bar layer. A menu created
    /// as a child of an icon has to move to the root first: X stacks siblings
    /// within one parent, so raising it inside the tray subtree cannot lift it
    /// above the bar windows, which are siblings of the tray container.
    fn track_tray_menu(&self, win: Window) -> Result {
        if !TRAY_MENUS_ABOVE_BAR || win == 0 {
            return Ok(());
        }
        {
            let mut menus = self.tray_menus.borrow_mut();
            if menus.contains(&win) {
                return Ok(());
            }
            menus.push(win);
        }
        let parent = self.conn.query_tree(win)?.reply()?.parent;
        if parent == self.tray.window || self.is_tray_icon(parent) {
            if let Ok(coords) = self
                .conn
                .translate_coordinates(win, self.root, 0, 0)?
                .reply()
            {
                self.conn
                    .reparent_window(win, self.root, coords.dst_x, coords.dst_y)?;
            }
        }
        let _ = self
            .conn
            .configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        self.conn.flush()?;
        Ok(())
    }

    fn raise_tray_menus(&self) {
        for &win in self.tray_menus.borrow().iter() {
            let _ = self
                .conn
                .configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        }
    }

    /// Is `win` an override-redirect root child the WM does not manage? Menus
    /// and tooltips are almost always mapped that way. Nested children of a
    /// client are excluded: they already follow their parent's place in the
    /// root stack and cannot be raised above root siblings.
    fn is_unmanaged_overlay(&self, win: Window) -> bool {
        if win == 0 || win == self.root || self.is_our_window(win) || self.is_managed(win) {
            return false;
        }
        let Some(attrs) = self
            .conn
            .get_window_attributes(win)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return false;
        };
        if !attrs.override_redirect || attrs.class == WindowClass::INPUT_ONLY {
            return false;
        }
        let parent = self
            .conn
            .query_tree(win)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.parent);
        parent == Some(self.root)
    }

    /// A popup announces itself with a popup window type or `WM_TRANSIENT_FOR`.
    /// Such windows belong above the bar layer, like tray menus do.
    fn is_overlay_popup(&self, win: Window) -> bool {
        self.is_unmanaged_overlay(win)
            && (is_popup_win_type(self.read_win_type(win))
                || self.read_transient_for(win).is_some())
    }

    /// Remember an unmanaged root child seen on MapNotify and put it in its
    /// layer. Override-redirect windows never send MapRequest, so this is the
    /// only chance to see them before a later restack buries them under a newly
    /// mapped tiled client.
    fn track_overlay(&self, win: Window) -> Result {
        if !self.is_unmanaged_overlay(win) {
            return Ok(());
        }
        let popup = self.is_overlay_popup(win);
        {
            let mut tracked = if popup {
                self.popup_windows.borrow_mut()
            } else {
                self.overlay_windows.borrow_mut()
            };
            if tracked.contains(&win) {
                return Ok(());
            }
            tracked.push(win);
        }
        self.conn
            .configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
        // A generic OSD must not hide the bar that was on top before it mapped.
        if !popup {
            self.raise_bars()?;
        }
        self.conn.flush()?;
        Ok(())
    }

    /// Restore the unmanaged overlay layers after clients and bars have been
    /// restacked. Generic overlays go below the bar, popups above it.
    fn raise_overlays(&self) {
        for &win in self.overlay_windows.borrow().iter() {
            let _ = self
                .conn
                .configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        }
    }

    fn raise_popups(&self) {
        for &win in self.popup_windows.borrow().iter() {
            let _ = self
                .conn
                .configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        }
    }

    /// dwm's `updatesizehints()`, using x11rb's `WM_SIZE_HINTS` parser.
    fn read_size_hints(&self, win: Window) -> Result<SizeHints> {
        let Some(parsed) = WmSizeHints::get_normal_hints(&self.conn, win)?.reply()? else {
            return Ok(SizeHints::default());
        };
        let (min_w, min_h) = parsed.min_size.unwrap_or((0, 0));
        let (max_w, max_h) = parsed.max_size.unwrap_or((0, 0));
        let (base_w, base_h) = parsed.base_size.unwrap_or((min_w, min_h));
        let (inc_w, inc_h) = parsed.size_increment.unwrap_or((0, 0));
        let (min_aspect, max_aspect) = parsed.aspect.map_or((0.0, 0.0), |(lo, hi)| {
            let lo = if lo.numerator != 0 {
                lo.denominator as f64 / lo.numerator as f64
            } else {
                0.0
            };
            let hi = if hi.denominator != 0 {
                hi.numerator as f64 / hi.denominator as f64
            } else {
                0.0
            };
            (lo, hi)
        });
        Ok(SizeHints {
            min_w: min_w.max(0),
            min_h: min_h.max(0),
            max_w: max_w.max(0),
            max_h: max_h.max(0),
            base_w: base_w.max(0),
            base_h: base_h.max(0),
            inc_w: inc_w.max(0),
            inc_h: inc_h.max(0),
            min_aspect,
            max_aspect,
            requested_pos: parsed.position.map(|(_, x, y)| (x, y)),
            user_position: matches!(
                parsed.position,
                Some((WmSizeHintsSpecification::UserSpecified, _, _))
            ),
            requested_size: parsed.size.map(|(_, w, h)| (w, h)),
            gravity: parsed.win_gravity,
        })
    }

    fn read_wm_hints(&self, win: Window) -> (bool, bool) {
        // returns (wants_input, urgent); defaults (true, false)
        let Ok(cookie) =
            self.conn
                .get_property(false, win, AtomEnum::WM_HINTS, AtomEnum::ANY, 0, 9)
        else {
            return (true, false);
        };
        let Ok(reply) = cookie.reply() else {
            return (true, false);
        };
        let vals: Vec<u32> = reply.value32().map(|it| it.collect()).unwrap_or_default();
        if vals.is_empty() {
            return (true, false);
        }
        let flags = vals[0];
        let input_hint = (flags & (1 << 0)) != 0;
        let urgency_hint = (flags & (1 << 8)) != 0;
        let wants_input = if input_hint && vals.len() >= 2 {
            vals[1] != 0
        } else {
            true
        };
        (wants_input, urgency_hint)
    }

    fn read_transient_for(&self, win: Window) -> Option<Window> {
        self.conn
            .get_property(
                false,
                win,
                self.atoms.wm_transient_for,
                AtomEnum::WINDOW,
                0,
                1,
            )
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().and_then(|mut it| it.next()))
    }

    fn read_net_wm_pid(&self, win: Window) -> Option<u32> {
        self.conn
            .get_property(false, win, self.atoms.net_wm_pid, AtomEnum::CARDINAL, 0, 1)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().and_then(|mut it| it.next()))
    }

    /// `_NET_WM_STRUT_PARTIAL` (preferred) or `_NET_WM_STRUT`, cached on the
    /// client so work-area updates never block on the X server.
    fn read_strut(&self, win: Window) -> Option<[u32; 4]> {
        let read = |atom: u32, len: u32| -> Option<[u32; 4]> {
            let reply = self
                .conn
                .get_property(false, win, atom, AtomEnum::CARDINAL, 0, len)
                .ok()?
                .reply()
                .ok()?;
            let mut values = reply.value32()?;
            let left = values.next()?;
            let right = values.next()?;
            let top = values.next()?;
            let bottom = values.next()?;
            Some([left, right, top, bottom])
        };
        read(self.atoms.net_wm_strut_partial, 12).or_else(|| read(self.atoms.net_wm_strut, 4))
    }

    fn read_net_wm_state(&self, win: Window) -> Vec<u32> {
        self.conn
            .get_property(false, win, self.atoms.net_wm_state, AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|it| it.collect()))
            .unwrap_or_default()
    }

    fn read_net_wm_state_modal(&self, win: Window) -> bool {
        self.read_net_wm_state(win)
            .contains(&self.atoms.net_wm_state_modal)
    }

    /// Workspace the previous WM recorded for `win`, if any. Application-sent
    /// `_NET_WM_DESKTOP` messages are ignored (see `client_message`), but at
    /// startup this property is the only way to tell where a window that is
    /// currently unmapped belongs.
    fn read_net_wm_desktop(&self, win: Window) -> Option<u32> {
        self.conn
            .get_property(
                false,
                win,
                self.atoms.net_wm_desktop,
                AtomEnum::CARDINAL,
                0,
                1,
            )
            .ok()?
            .reply()
            .ok()?
            .value32()?
            .next()
    }

    /// Turn an EWMH desktop index into the tag bit rwm uses internally.
    /// 0xFFFFFFFF means "all desktops", matching `set_client_desktop`.
    fn desktop_to_tags(desk: u32) -> Option<u32> {
        if desk == 0xFFFF_FFFF {
            Some(TAGMASK)
        } else if desk < TAG_COUNT {
            Some(1u32 << desk)
        } else {
            None
        }
    }

    fn read_rwm_monitor(&self, win: Window) -> Option<Rect> {
        let reply = self
            .conn
            .get_property(false, win, self.atoms.rwm_monitor, AtomEnum::CARDINAL, 0, 4)
            .ok()?
            .reply()
            .ok()?;
        let mut vals = reply.value32()?;
        let x = vals.next()? as i32;
        let y = vals.next()? as i32;
        let w = vals.next()?;
        let h = vals.next()?;
        Some(Rect { x, y, w, h })
    }

    fn monitor_for_saved_rect(&self, rect: Rect) -> Option<usize> {
        if let Some((i, _)) = self
            .monitors
            .iter()
            .enumerate()
            .find(|(_, m)| m.rect == rect)
        {
            return Some(i);
        }
        let cx = rect.x + rect.w as i32 / 2;
        let cy = rect.y + rect.h as i32 / 2;
        Some(self.monitor_at(cx, cy))
    }

    fn set_rwm_monitor(&self, win: Window, mi: usize) -> Result {
        let Some(m) = self.monitors.get(mi) else {
            return Ok(());
        };
        let r = m.rect;
        self.conn.change_property32(
            PropMode::REPLACE,
            win,
            self.atoms.rwm_monitor,
            AtomEnum::CARDINAL,
            &[r.x as u32, r.y as u32, r.w, r.h],
        )?;
        Ok(())
    }

    fn read_wm_class(&self, win: Window) -> Option<(String, String)> {
        let reply = self
            .conn
            .get_property(false, win, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64)
            .ok()?
            .reply()
            .ok()?;
        if reply.value.is_empty() {
            return None;
        }
        let mut parts = reply
            .value
            .split(|&b| b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).into_owned());
        let instance = parts.next()?;
        let class = parts.next().unwrap_or_default();
        Some((instance, class))
    }

    fn read_wm_role(&self, win: Window) -> Option<String> {
        let reply = self
            .conn
            .get_property(false, win, self.atoms.wm_role, AtomEnum::STRING, 0, 64)
            .ok()?
            .reply()
            .ok()?;
        if reply.value.is_empty() {
            return None;
        }
        // Remove trailing null byte if present
        let s = reply.value;
        let s = if s.last() == Some(&0) {
            &s[..s.len() - 1]
        } else {
            &s[..]
        };
        Some(String::from_utf8_lossy(s).into_owned())
    }

    /// Detect if window is a Picture-in-Picture window (e.g., Firefox/Chrome PiP)
    /// These have WM_WINDOW_ROLE="PictureInPicture" and _NET_WM_WINDOW_TYPE_UTILITY
    fn is_pip_window(&self, win: Window, win_type: WinType) -> bool {
        // Check for the specific PiP role
        if let Some(role) = self.read_wm_role(win) {
            if role == "PictureInPicture" {
                return true;
            }
        }
        // Also check for utility type windows with PiP in name
        if win_type == WinType::Utility {
            let name = self.read_window_name(win);
            if name.to_lowercase().contains("picture-in-picture")
                || name.to_lowercase().contains("picture in picture")
            {
                return true;
            }
        }
        false
    }

    fn read_window_name(&self, win: Window) -> String {
        let utf8 = self
            .conn
            .get_property(
                false,
                win,
                self.atoms.net_wm_name,
                self.atoms.utf8_string,
                0,
                256,
            )
            .ok()
            .and_then(|c| c.reply().ok());
        if let Some(r) = utf8.filter(|r| !r.value.is_empty()) {
            return String::from_utf8_lossy(&r.value).into_owned();
        }
        self.conn
            .get_property(false, win, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 256)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).into_owned())
            .unwrap_or_default()
    }

    fn should_ignore_window(&self, win: Window) -> bool {
        if let Some((instance, class)) = self.read_wm_class(win) {
            if instance.eq_ignore_ascii_case("picom") || class.eq_ignore_ascii_case("picom") {
                return true;
            }
        }
        let name = self.read_window_name(win);
        name.starts_with("Qt Selection Owner for ") || name.starts_with("Qt Clipboard Owner for ")
    }

    fn read_win_type(&self, win: Window) -> WinType {
        let cookie = match self.conn.get_property(
            false,
            win,
            self.atoms.net_wm_window_type,
            AtomEnum::ATOM,
            0,
            16,
        ) {
            Ok(c) => c,
            Err(_) => return WinType::Normal,
        };
        let reply = match cookie.reply() {
            Ok(r) => r,
            Err(_) => return WinType::Normal,
        };
        if reply.format == 0 {
            return WinType::Normal;
        }
        if let Some(atoms) = reply.value32() {
            for a in atoms {
                if a == self.atoms.net_wm_window_type_dialog {
                    return WinType::Dialog;
                } else if a == self.atoms.net_wm_window_type_utility {
                    return WinType::Utility;
                } else if a == self.atoms.net_wm_window_type_toolbar {
                    return WinType::Toolbar;
                } else if a == self.atoms.net_wm_window_type_menu {
                    return WinType::Menu;
                } else if a == self.atoms.net_wm_window_type_dropdown_menu {
                    return WinType::DropdownMenu;
                } else if a == self.atoms.net_wm_window_type_popup_menu {
                    return WinType::PopupMenu;
                } else if a == self.atoms.net_wm_window_type_tooltip {
                    return WinType::Tooltip;
                } else if a == self.atoms.net_wm_window_type_notification {
                    return WinType::Notification;
                } else if a == self.atoms.net_wm_window_type_splash {
                    return WinType::Splash;
                } else if a == self.atoms.net_wm_window_type_dock {
                    return WinType::Dock;
                } else if a == self.atoms.net_wm_window_type_desktop {
                    return WinType::Desktop;
                }
            }
        }
        WinType::Normal
    }

    /// The monitor's area below the bar, set by `update_bar_pos`.
    fn work(&self, mi: usize) -> Rect {
        let m = &self.monitors[mi];
        Rect {
            x: m.wx,
            y: m.wy,
            w: m.ww as u32,
            h: m.wh as u32,
        }
    }

    /// The visible tiled windows on `mi` in stack order.
    fn tiled_order(&self, mi: usize) -> Vec<Window> {
        self.clients
            .iter()
            .filter(|c| c.mon == mi && !c.floating && !c.dragging && self.is_visible(c))
            .map(|c| c.win)
            .collect()
    }

    /// Number of tiled windows on `mi`, without allocating the window list.
    fn tiled_order_count(&self, mi: usize) -> usize {
        self.clients
            .iter()
            .filter(|c| c.mon == mi && !c.floating && !c.dragging && self.is_visible(c))
            .count()
    }

    /// The outer box `win` is drawn in: the monitor for a fullscreen client,
    /// otherwise its floating geometry or its tile.
    fn geometry(&self, mi: usize, win: Window) -> Option<Rect> {
        let c = self
            .client_index_of(win)
            .and_then(|idx| self.clients.get(idx))?;
        if c.fullscreen {
            let m = self.monitors[c.mon].rect;
            return Some(Rect {
                x: m.x,
                y: m.y,
                w: m.w,
                h: m.h,
            });
        }
        if c.floating || c.dragging {
            return Some(c.geom);
        }
        self.layout_mon(mi)
            .into_iter()
            .find(|(w, _)| *w == win)
            .map(|(_, r)| r)
    }

    /// The monitor already showing the transient parent. A dialog belongs on
    /// its parent's monitor even when the pointer is somewhere else, so this is
    /// consulted before falling back to the monitor under the pointer.
    fn transient_monitor(&self, transient: Option<Window>) -> Option<usize> {
        let parent = transient?;
        self.clients
            .iter()
            .find(|c| c.win == parent)
            .map(|c| c.mon)
    }

    /// The monitor of an application identified by `_NET_WM_PID`. Parentless
    /// notification windows (Chromium/Electron set the type but not
    /// `WM_TRANSIENT_FOR`) use this instead of following the pointer onto an
    /// unrelated monitor. A focused window of the process is the best anchor,
    /// otherwise the most recently stacked one is used.
    fn pid_monitor(&self, pid: u32) -> Option<usize> {
        let same_app = |c: &&Client| c.pid == Some(pid);
        for (mi, m) in self.monitors.iter().enumerate() {
            if let Some(sel) = m.sel {
                if self.clients.iter().filter(same_app).any(|c| c.win == sel && c.mon == mi) {
                    return Some(mi);
                }
            }
        }
        self.clients
            .iter()
            .filter(same_app)
            .max_by_key(|c| c.stack_seq)
            .map(|c| c.mon)
    }

    /// The box of a client's transient parent, when it is managed. A tiled
    /// parent has no `geom`, so this uses its actual layout/frame geometry.
    fn transient_geometry(&self, transient: Option<Window>, fallback_mon: usize) -> Option<Rect> {
        let parent = transient?;
        let pm = self
            .clients
            .iter()
            .find(|c| c.win == parent)
            .map(|c| c.mon)
            .unwrap_or(fallback_mon);
        self.geometry(pm, parent)
    }

    /// Where an automatically placed floating window goes after a resize that
    /// did not come with a new position: on its parent, or work-area center.
    fn auto_float_origin(&self, c: &Client, w: i32, h: i32) -> (i32, i32) {
        let area = self
            .transient_geometry(c.transient_for, c.mon)
            .unwrap_or_else(|| self.work(c.mon));
        centered_in(area, w, h)
    }

    /// dwm's `getgaps()`: the gaps in use for the current window count.
    fn effective_gaps(&self, mi: usize) -> Gaps {
        self.effective_gaps_for(mi, self.tiled_order_count(mi))
    }

    /// `effective_gaps` when the caller already counted the tiled windows.
    fn effective_gaps_for(&self, mi: usize, n: usize) -> Gaps {
        let m = &self.monitors[mi];
        effective_gaps_for(
            self.gaps_enabled,
            config::SMARTGAPS,
            n,
            m.gaps.oh,
            m.gaps.ov,
            m.gaps.ih,
            m.gaps.iv,
        )
    }

    /// The area tiled windows are laid out in: `work` inside the outer gaps.
    fn tile_area(&self, mi: usize) -> Rect {
        self.tile_area_for(mi, self.tiled_order_count(mi))
    }

    /// `tile_area` when the caller already counted the tiled windows.
    fn tile_area_for(&self, mi: usize, n: usize) -> Rect {
        tree::inset(self.work(mi), &self.effective_gaps_for(mi, n))
    }

    /// dwm's `updatebarpos()`, without the showtab branch.
    fn update_bar_pos(&mut self, mi: usize) {
        let bh = self.bar_h();
        let m = &mut self.monitors[mi];
        m.wy = m.rect.y;
        m.wh = m.rect.h as i32;
        if m.showbar {
            if FLOATBAR {
                m.wh = m.wh - (m.gaps.oh + bh).max(0);
                m.by = if TOPBAR {
                    m.wy + m.gaps.oh
                } else {
                    m.wy + m.wh
                };
            } else {
                m.wh = m.wh - bh;
                m.by = if TOPBAR { m.wy } else { m.wy + m.wh };
            }
            if TOPBAR {
                m.wy += if FLOATBAR { bh + m.gaps.oh } else { bh };
            }
        } else {
            m.by = -bh - m.gaps.oh;
        }
    }

    /// Creates the bar windows and markers for every monitor.
    fn update_bars(&mut self) -> Result {
        for mi in 0..self.monitors.len() {
            self.create_monitor_ui(mi)?;
        }
        Ok(())
    }

    /// dwm gives the bar windows `WM_CLASS(STRING) = "dwm", "dwm"`. Apply it
    /// to the sections, center and tray; Finder/notification popups and the
    /// separate markers manage their own classes.
    fn set_bar_window_class(&self, win: Window) -> Result {
        self.conn
            .change_property8(
                PropMode::REPLACE,
                win,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                b"dwm\0dwm\0",
            )?
            .check()?;
        Ok(())
    }

    /// Creates the bar windows and markers for a single monitor.
    fn create_monitor_ui(&mut self, mi: usize) -> Result {
        let bh = self.bar_h() as u16;
        let root_colormap = self
            .conn
            .get_window_attributes(self.root)?
            .reply()?
            .colormap;
        let marker_pixel = self
            .conn
            .alloc_color(root_colormap, 0xB8B8, 0xE9E9, 0xB4B4)?
            .reply()?
            .pixel;
        let bar_events = EventMask::EXPOSURE
            | EventMask::ENTER_WINDOW
            | EventMask::LEAVE_WINDOW
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION;

        let r = self.monitors[mi].rect;
        let cmap = self.conn.generate_id()?;
        self.conn
            .create_colormap(ColormapAlloc::NONE, cmap, self.root, self.visual_id)?;

        let mut wins = [0 as Window; 4];
        for (i, win) in wins.iter_mut().enumerate() {
            *win = self.conn.generate_id()?;
            let aux = CreateWindowAux::new()
                .background_pixel(BAR_BACKGROUND_PIXEL)
                .border_pixel(0)
                .bit_gravity(Gravity::NORTH_WEST)
                .colormap(cmap)
                .override_redirect(1)
                .event_mask(bar_events);
            // wins[0] is the tag strip; show a hand cursor over its cells.
            let aux = if i == 0 {
                aux.cursor(self.tag_cursor)
            } else {
                aux
            };
            self.conn
                .create_window(
                    self.depth,
                    *win,
                    self.root,
                    r.x as i16,
                    r.y as i16,
                    1,
                    bh,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    self.visual_id,
                    &aux,
                )?
                .check()?;
            self.set_bar_window_class(*win)?;
            self.conn.map_window(*win)?;
            self.bar_mapped.borrow_mut().insert(*win);
        }

        let center = self.conn.generate_id()?;
        let argb_ok = self.finder_argb_visual != 0
            && self
                .conn
                .create_window(
                    self.finder_argb_depth,
                    center,
                    self.root,
                    r.x as i16,
                    r.y as i16,
                    1,
                    bh,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    self.finder_argb_visual,
                    &CreateWindowAux::new()
                        .background_pixel(BAR_TRANSPARENT_PIXEL)
                        .border_pixel(0)
                        .bit_gravity(Gravity::NORTH_WEST)
                        .colormap(self.finder_argb_colormap)
                        .override_redirect(1)
                        .event_mask(bar_events),
                )?
                .check()
                .is_ok();
        if !argb_ok {
            self.finder_argb_visual = 0;
            self.finder_argb_depth = 0;
            if self.finder_argb_colormap != 0 {
                let _ = self.conn.free_colormap(self.finder_argb_colormap);
            }
            self.finder_argb_colormap = 0;
            self.finder_argb_visual_ptr = std::ptr::null_mut();
            self.conn
                .create_window(
                    self.depth,
                    center,
                    self.root,
                    r.x as i16,
                    r.y as i16,
                    1,
                    bh,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    self.visual_id,
                    &CreateWindowAux::new()
                        .background_pixel(BAR_BACKGROUND_PIXEL)
                        .border_pixel(0)
                        .bit_gravity(Gravity::NORTH_WEST)
                        .colormap(cmap)
                        .override_redirect(1)
                        .event_mask(bar_events),
                )?
                .check()?;
        }
        self.set_bar_window_class(center)?;
        self.conn.map_window(center)?;
        self.bar_mapped.borrow_mut().insert(center);

        // The clock text is a separate override-redirect window so it is not
        // painted into the animated center visualizer. It keeps a fixed size
        // and position on the clock base; an empty input shape lets pointer
        // events fall through to the center window, which still owns the
        // notification hover hit region. On an ARGB visual the window has no
        // background of its own, so the visualizer behind it shows through.
        let clock_argb = self.finder_argb_visual != 0
            && !self.finder_argb_visual_ptr.is_null()
            && self.clock_drw.is_some();
        let (clock_depth, clock_visual, clock_cmap, clock_bg) = if clock_argb {
            (
                self.finder_argb_depth,
                self.finder_argb_visual,
                self.finder_argb_colormap,
                BAR_TRANSPARENT_PIXEL,
            )
        } else {
            (self.depth, self.visual_id, cmap, BAR_BACKGROUND_PIXEL)
        };
        let barclockwin = self.conn.generate_id()?;
        self.conn
            .create_window(
                clock_depth,
                barclockwin,
                self.root,
                r.x as i16,
                r.y as i16,
                1,
                bh,
                0,
                WindowClass::INPUT_OUTPUT,
                clock_visual,
                &CreateWindowAux::new()
                    .background_pixel(clock_bg)
                    .border_pixel(0)
                    .bit_gravity(Gravity::NORTH_WEST)
                    .colormap(clock_cmap)
                    .override_redirect(1)
                    .event_mask(EventMask::EXPOSURE),
            )?
            .check()?;
        if let Ok(cookie) = self.conn.shape_rectangles(
            SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            barclockwin,
            0,
            0,
            &[],
        ) {
            let _ = cookie.check();
        }
        self.conn
            .change_property8(
                PropMode::REPLACE,
                barclockwin,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                b"dwm-clock-ex\0",
            )?
            .check()?;
        self.conn
            .change_property8(
                PropMode::REPLACE,
                barclockwin,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                b"dwm-clock-ex\0dwm-clock-ex\0",
            )?
            .check()?;
        self.conn.map_window(barclockwin)?;
        self.bar_mapped.borrow_mut().insert(barclockwin);

        let mpris_markerwin = self.conn.generate_id()?;
        self.conn
            .create_window(
                0,
                mpris_markerwin,
                self.root,
                0,
                0,
                24,
                16,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .background_pixel(marker_pixel)
                    .border_pixel(0)
                    .override_redirect(1)
                    .event_mask(
                        EventMask::ENTER_WINDOW
                            | EventMask::LEAVE_WINDOW
                            | EventMask::BUTTON_PRESS
                            | EventMask::BUTTON_RELEASE
                            | EventMask::POINTER_MOTION,
                    ),
            )?
            .check()?;
        self.conn
            .change_property8(
                PropMode::REPLACE,
                mpris_markerwin,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                b"dwm-mpris-volume-marker",
            )?
            .check()?;
        self.conn
            .change_property8(
                PropMode::REPLACE,
                mpris_markerwin,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                b"dwm-mpris-volume-marker\0dwm-mpris-volume-marker\0",
            )?
            .check()?;

        let finder_markerwin = self.conn.generate_id()?;
        let white = unsafe { xlib::XWhitePixel(self.drw.dpy(), self.drw.screen()) };
        self.conn
            .create_window(
                0,
                finder_markerwin,
                self.root,
                0,
                0,
                crate::config::FINDER_MARKER_WIDTH as u16,
                38,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .background_pixel(white as u32)
                    .border_pixel(0)
                    .override_redirect(1),
            )?
            .check()?;
        // The marker is only a visual overlay. Give it an empty input shape so
        // clicks and wheel events land on the Finder popup underneath instead:
        // while Finder holds a pointer grab, events over a window that selects
        // no buttons are swallowed (XI2 watchers still see them), which made
        // the highlighted row unclickable and unscrollable.
        if let Ok(cookie) = self.conn.shape_rectangles(
            SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            finder_markerwin,
            0,
            0,
            &[],
        ) {
            let _ = cookie.check();
        }
        self.conn
            .change_property8(
                PropMode::REPLACE,
                finder_markerwin,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                b"dwm-finder-marker\0",
            )?
            .check()?;
        self.conn
            .change_property8(
                PropMode::REPLACE,
                finder_markerwin,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                b"dwm-finder-marker\0dwm-finder-marker\0",
            )?
            .check()?;

        // The dock has three X windows per monitor. The InputOnly trigger
        // strip sits in the bottom screen gap and only reports crossings; it is
        // kept at the bottom of the root-child stack so a client covering the
        // gap still gets its clicks. Two ARGB windows are mapped when the
        // trigger is entered: a translucent background window (flat fill, no
        // border, no rounded corners, input-transparent) and a transparent icon
        // window stacked above it that receives all pointer events. All are
        // override-redirect, so the WM stacks them itself.
        let dock_events = EventMask::EXPOSURE
            | EventMask::ENTER_WINDOW
            | EventMask::LEAVE_WINDOW
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION;
        let dock_trigger = self.conn.generate_id()?;
        self.conn
            .create_window(
                0,
                dock_trigger,
                self.root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                x11rb::COPY_FROM_PARENT,
                &CreateWindowAux::new().override_redirect(1).event_mask(
                    EventMask::ENTER_WINDOW
                        | EventMask::LEAVE_WINDOW
                        | EventMask::POINTER_MOTION
                        | EventMask::BUTTON_PRESS,
                ),
            )?
            .check()?;
        self.conn
            .change_property8(
                PropMode::REPLACE,
                dock_trigger,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                b"dwm-dock-trigger\0",
            )?
            .check()?;
        let dock_bg = self.conn.generate_id()?;
        let dock_icons = self.conn.generate_id()?;
        let (dock_depth, dock_visual, dock_cmap, dock_bg_pixel) = if self.dock_argb {
            (
                self.finder_argb_depth,
                self.finder_argb_visual,
                self.finder_argb_colormap,
                BAR_TRANSPARENT_PIXEL,
            )
        } else {
            (self.depth, self.visual_id, cmap, BAR_BACKGROUND_PIXEL)
        };
        // Background window: a 32-bit ARGB window painted with a
        // quarter-opaque black wash, so the compositor blends it over whatever
        // is behind the dock. It is classed `dwm-dock-panel` rather than
        // `dwm-dock-bg` so the picom rule that forces opacity 0.4 does not dim
        // the wash. No input events; an empty input shape makes it transparent
        // to clicks.
        self.conn
            .create_window(
                dock_depth,
                dock_bg,
                self.root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                dock_visual,
                &CreateWindowAux::new()
                    .background_pixel(dock_bg_pixel)
                    .border_pixel(0)
                    .bit_gravity(Gravity::NORTH_WEST)
                    .colormap(dock_cmap)
                    .override_redirect(1)
                    .event_mask(EventMask::EXPOSURE),
            )?
            .check()?;
        self.conn
            .change_property8(
                PropMode::REPLACE,
                dock_bg,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                b"dwm-dock-panel\0",
            )?
            .check()?;
        self.conn
            .change_property8(
                PropMode::REPLACE,
                dock_bg,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                b"dwm-dock-panel\0dwm-dock-panel\0",
            )?
            .check()?;
        // Icon window: transparent background, draws only icons, receives all
        // pointer events for the dock.
        self.conn
            .create_window(
                dock_depth,
                dock_icons,
                self.root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                dock_visual,
                &CreateWindowAux::new()
                    .background_pixel(dock_bg_pixel)
                    .border_pixel(0)
                    .bit_gravity(Gravity::NORTH_WEST)
                    .colormap(dock_cmap)
                    .override_redirect(1)
                    .event_mask(dock_events),
            )?
            .check()?;
        self.conn
            .change_property8(
                PropMode::REPLACE,
                dock_icons,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                b"dwm-dock-icons\0",
            )?
            .check()?;
        self.conn
            .change_property8(
                PropMode::REPLACE,
                dock_icons,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                b"dwm-dock-icons\0dwm-dock-icons\0",
            )?
            .check()?;

        let m = &mut self.monitors[mi];
        m.barwin = wins[0];
        m.bartitlewin = wins[1];
        m.barkbwin = wins[2];
        m.barrightwin = wins[3];
        m.barcenterwin = center;
        m.barclockwin = barclockwin;
        m.colormap = cmap;
        m.mpris_markerwin = mpris_markerwin;
        m.finder_markerwin = finder_markerwin;
        m.dock = crate::dock::DockPane::default();
        m.dock.trigger = dock_trigger;
        m.dock.bg = dock_bg;
        m.dock.icons = dock_icons;
        m.finder_marker_stacked.set(false);
        m.finder_marker_pos.set(None);
        m.finder_stacked.set(false);
        // The center window starts as the ordinary bar clock; Finder and
        // notifications change its class while they own it.
        self.center_kind.borrow_mut()[mi] = CenterKind::Dwm;
        self.set_bar_class(mi)?;
        Ok(())
    }

    /// Destroys the bar windows and markers for a single monitor.
    fn destroy_monitor_ui(&mut self, mi: usize) {
        let windows = {
            let m = &self.monitors[mi];
            [
                m.barwin,
                m.bartitlewin,
                m.barcenterwin,
                m.barclockwin,
                m.barkbwin,
                m.barrightwin,
                m.mpris_markerwin,
                m.finder_markerwin,
                m.dock.trigger,
                m.dock.bg,
                m.dock.icons,
            ]
        };
        for win in windows.into_iter().filter(|w| *w != 0) {
            let _ = self.conn.unmap_window(win);
            let _ = self.conn.destroy_window(win);
            self.bar_mapped.borrow_mut().remove(&win);
            self.bar_drawn.borrow_mut().remove(&win);
            self.clock_drawn.borrow_mut().remove(&win);
            self.dock_drawn.borrow_mut().remove(&win);
            self.force_windows.borrow_mut().remove(&win);
            self.geom_cache.borrow_mut().remove(&win);
        }
        let cmap = self.monitors[mi].colormap;
        if cmap != 0 {
            let _ = self.conn.free_colormap(cmap);
        }
        let m = &mut self.monitors[mi];
        m.barwin = 0;
        m.bartitlewin = 0;
        m.barcenterwin = 0;
        m.barclockwin = 0;
        m.barkbwin = 0;
        m.barrightwin = 0;
        m.mpris_markerwin = 0;
        m.finder_markerwin = 0;
        m.dock.clear_windows();
        m.colormap = 0;
    }

    fn tagsbarwidth(&self) -> i32 {
        tags_width(&self.metrics, TAG_LABEL, LAYOUT_SYMBOL)
    }

    /// Focused window's icon (or launcher glyph) plus selected client name,
    /// before the remaining-space budget is applied.
    fn bartitle_content_width(&self, mi: usize) -> i32 {
        let sel = self.monitors[mi].sel;
        let mut w: i32 = match sel.and_then(|win| self.client_icon(win)) {
            Some(icon) => CLIENT_ICON_LEFT_PAD + icon.width as i32 + CLIENT_ICON_SPACING,
            None => LAUNCHERS.iter().map(|name| self.metrics.textw(name)).sum(),
        };
        if let Some(sel) = sel {
            w += self.metrics.textw(&self.client_name(sel));
        }
        w
    }

    fn monitor_fullscreen(&self, mi: usize) -> bool {
        self.clients
            .iter()
            .any(|c| c.fullscreen && c.mon == mi && self.is_visible(c))
    }

    /// Owner of a monitor's center window, with Finder overriding notification.
    fn center_kind(&self, mi: usize) -> CenterKind {
        if mi == self.selmon && self.finder.is_active() {
            CenterKind::Finder
        } else if mi == self.selmon && self.clipboard.is_active() {
            CenterKind::Clipboard
        } else if mi == self.selmon && self.notification.is_center_active() {
            match self.notification.center_class() {
                crate::notification::CenterClass::History => CenterKind::History,
                crate::notification::CenterClass::Notification => CenterKind::Notification,
                crate::notification::CenterClass::Dwm => CenterKind::Dwm,
            }
        } else if mi == self.selmon && self.osd_active() {
            CenterKind::Osd
        } else {
            CenterKind::Dwm
        }
    }

    /// dwm's `barwidths()` via the shared bar layout model.
    fn barwidths(&self, mi: usize) -> BarWidths {
        let m = &self.monitors[mi];
        let barw = if FLOATBAR { m.ww - 2 * m.gaps.ov } else { m.ww };
        let status_w = if let Some(custom) = &self.bar_status.custom {
            self.metrics.status_width(custom)
        } else {
            self.metrics.status_runs_width(&self.bar_status)
        };
        // dwm's `barwidths()` reserves `finder_popup_width()` for the selected
        // center window while Finder is open, so the popup never overlaps the
        // title or status sections.
        let cw = if mi == self.selmon && self.finder.is_active() {
            self.finder.popup_width() as i32
        } else if mi == self.selmon && self.clipboard.is_active() {
            config::CLIPBOARD_WIDTH
        } else if mi == self.selmon && self.notification.is_center_active() {
            self.notification.popup_size(self.bar_h()).0 as i32
        } else {
            self.metrics.text_width(&self.clock) + 2 * CLOCKPAD
        };
        bar_widths(&BarWidthsInput {
            bar_w: barw,
            tags_width: self.tagsbarwidth(),
            title_content_width: self.bartitle_content_width(mi),
            kb_text_width: self.metrics.text_width(&self.kbstr),
            status_width: status_w,
            center_width: cw,
            tray_width: self.tray_width(mi),
            mpris_expanded: self.mpris_hovered && mi == self.selmon && self.mpris.present,
        })
    }

    /// Whether the audio growth applies to this monitor. Only the monitor
    /// under the pointer animates, and not while Finder, clipboard,
    /// notification history, or the volume/brightness OSD owns the center window.
    fn clock_animated(&self, mi: usize) -> bool {
        mi == self.selmon
            && !self.finder.is_active()
            && !self.clipboard.is_active()
            && !self.notification.is_center_active()
            && !self.osd_active()
    }

    fn clock_left_extra(&self, mi: usize) -> i32 {
        if self.clock_animated(mi) {
            self.clock_extra_left
        } else {
            0
        }
    }

    fn clock_right_extra(&self, mi: usize) -> i32 {
        if self.clock_animated(mi) {
            self.clock_extra_right
        } else {
            0
        }
    }

    fn osd_target_width(bh: i32) -> i32 {
        // Compact pill: close to the reference's aspect ratio while still
        // leaving room for the icon and the percentage at bar height.
        (bh * 6).clamp(180, 240)
    }

    fn osd_size(&self, bh: i32) -> (i32, i32) {
        let w = self
            .osd
            .as_ref()
            .map_or_else(|| Self::osd_target_width(bh), |o| o.width);
        (w.max(1), bh)
    }

    /// The gap available to the center section: `(left, right, cw)`, or `None`
    /// when the title and right bar leave no room for a `BARGAP` on each side.
    fn clock_gap(&self, mi: usize) -> Option<(i32, i32, i32)> {
        let m = &self.monitors[mi];
        let b = self.barwidths(mi);
        let lx = if FLOATBAR { m.wx + m.gaps.ov } else { m.wx };
        let kx = lx + b.tw + BARGAP;
        let title_right = kx + b.kw + BARGAP + b.tlw;
        // rightbar_x() reserves the systray, so the clock follows the right
        // bar left when tray icons appear instead of staying at the old edge.
        let rx = self.rightbar_x(mi);
        if rx - title_right < b.cw + 2 * BARGAP {
            return None;
        }
        Some((title_right, rx, b.cw))
    }

    /// dwm's center section placement from `resizebarwin()`: the animated
    /// visualizer window's `(x, width)` on monitor `mi`, or `None` when there
    /// is no room for it. The clock text has its own fixed window below; this
    /// window only grows on the side that is playing.
    fn clock_place(&self, mi: usize) -> Option<(i32, i32)> {
        let (left, right, cw) = self.clock_gap(mi)?;
        let extra_left = self.clock_left_extra(mi);
        let extra_right = self.clock_right_extra(mi);
        clock_bar_rect(left, right, cw, extra_left, extra_right)
    }

    /// `(x, width)` of the fixed text clock window: the normal clock rectangle,
    /// centered in the same gap and independent of the visualizer growth.
    fn clock_text_place(&self, mi: usize) -> Option<(i32, i32)> {
        let (left, right, cw) = self.clock_gap(mi)?;
        let tw = self.metrics.text_width(&self.clock) + 2 * CLOCKPAD;
        Some((centered_bar_x(left, right, cw, tw)?, tw))
    }

    /// Whether the fixed text clock is shown over monitor `mi`'s center window.
    /// Finder and the clipboard show it only while their query is empty, so the
    /// idle prompt is the clock and typing replaces it with the search text.
    fn clock_text_over_center(&self, mi: usize) -> bool {
        if mi != self.selmon {
            return true;
        }
        if self.finder.is_active() {
            return self.finder.query_is_empty();
        }
        if self.clipboard.is_active() {
            return self.clipboard.query_is_empty();
        }
        if self.osd_active() {
            return false;
        }
        !self.notification.is_center_active()
    }

    /// Maps or unmaps a bar window only when its state actually changes. The
    /// old code sent MapWindow for every mapped window on every bar frame.
    fn set_mapped(&self, win: Window, map: bool) -> Result {
        let mut mapped = self.bar_mapped.borrow_mut();
        if mapped.contains(&win) == map {
            return Ok(());
        }
        if map {
            self.conn.map_window(win)?;
            mapped.insert(win);
            // Mapping is not enough for the compositor to repaint the window:
            // X discarded its contents on the unmap (no backing store), and
            // after a fullscreen round-trip the frame data is identical to the
            // last drawn one, so draw_bars() would skip every section and no
            // damage ever reaches the compositor. Force a redraw of this
            // section on the next draw pass; drw.map()'s XCopyArea is what
            // generates the damage that makes the bar appear again.
            self.force_windows.borrow_mut().insert(win);
        } else {
            self.conn.unmap_window(win)?;
            mapped.remove(&win);
        }
        // Mapping another bar section can raise it over the popup. Do not
        // invalidate for the popup or its own marker: that would restack them
        // again while the pointer is hovering the marker.
        let center_owned = (self.finder.is_active()
            && self
                .monitors
                .iter()
                .any(|m| m.barcenterwin == win || m.finder_markerwin == win))
            || (self.clipboard.is_active() && self.monitors.iter().any(|m| m.barcenterwin == win))
            || (self.notification.is_center_active()
                && self.monitors.iter().any(|m| m.barcenterwin == win));
        if !center_owned {
            self.invalidate_finder_stacking();
        }
        Ok(())
    }

    /// Whether a bar section needs its pixels copied again. An Expose event
    /// forces a repaint even when the cached key matches.
    fn section_changed(&self, win: Window, key: &str) -> bool {
        self.force_windows.borrow().contains(&win)
            || self.bar_drawn.borrow().get(&win).map(String::as_str) != Some(key)
    }

    /// Configures `win` only when its geometry actually changes. This keeps the
    /// per-tick bar layout work from generating X requests and damage. Returns
    /// whether a configure request was sent. `border` is `None` for InputOnly
    /// windows: X rejects a border-width field on them with BadMatch, even when
    /// the value is zero, so the field has to be omitted from the request.
    fn configure_cached(
        &self,
        win: Window,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        border: Option<u32>,
    ) -> Result<bool> {
        let (w, h) = (w.max(1) as u32, h.max(1) as u32);
        let key = (x, y, w, h, border);
        if self.geom_cache.borrow().get(&win) == Some(&key) {
            return Ok(false);
        }
        let mut aux = ConfigureWindowAux::new().x(x).y(y).width(w).height(h);
        if let Some(border) = border {
            aux = aux.border_width(border);
        }
        self.conn.configure_window(win, &aux)?;
        self.geom_cache.borrow_mut().insert(win, key);
        Ok(true)
    }

    fn place_cached(&self, win: Window, x: i32, y: i32, w: i32, h: i32) -> Result {
        self.configure_cached(win, x, y, w, h, Some(0))?;
        Ok(())
    }

    /// dwm's `configure()`: tells the client the geometry the WM settled on.
    /// The X server also reports the real configure, but the explicit one is
    /// what dwm sends and some clients rely on it to repaint during a drag.
    fn send_configure(
        &self,
        win: Window,
        rect: Rect,
        inner_w: u32,
        inner_h: u32,
        border: u32,
    ) -> Result {
        let event = ConfigureNotifyEvent {
            response_type: CONFIGURE_NOTIFY_EVENT,
            sequence: 0,
            event: win,
            window: win,
            above_sibling: NONE,
            x: rect.x as i16,
            y: rect.y as i16,
            width: inner_w as u16,
            height: inner_h as u16,
            border_width: border as u16,
            override_redirect: false,
        };
        self.conn
            .send_event(false, win, EventMask::STRUCTURE_NOTIFY, event)?;
        Ok(())
    }

    /// Configures one client and sends dwm's synthetic `ConfigureNotify` only
    /// when the geometry changed. Returns the geometry actually applied, after
    /// `WM_NORMAL_HINTS` for floating clients, and whether it changed.
    fn place_client(&self, c: &Client, rect: Rect) -> Result<(Rect, bool)> {
        let border = client_border(c);
        // A fullscreen client owns the whole monitor: no border and no size
        // hint clamping, so its content matches the screen exactly.
        let rect = if c.floating && !c.fullscreen {
            constrain_size(&c.hints, rect, border, self.bar_h())
        } else {
            rect
        };
        let inner_w = (rect.w as i32 - 2 * border).max(1) as u32;
        let inner_h = (rect.h as i32 - 2 * border).max(1) as u32;
        let changed = self.configure_cached(
            c.win,
            rect.x,
            rect.y,
            inner_w as i32,
            inner_h as i32,
            Some(border as u32),
        )?;
        if changed {
            self.send_configure(c.win, rect, inner_w, inner_h, border as u32)?;
        }
        Ok((rect, changed))
    }

    /// dwm's `resizebarwin()`, without the systray, Finder, notification and
    /// MPRIS sections. Both center windows are placed by the clock thread: the
    /// visualizer follows the audio growth, the text stays at the base center.
    fn resize_bar_win(&self, mi: usize) -> Result {
        let m = &self.monitors[mi];
        let bh = self.bar_h();
        // If any fullscreen client is on this monitor, hide the bar entirely.
        let has_fullscreen = self
            .clients
            .iter()
            .any(|c| c.fullscreen && c.mon == mi && self.is_visible(c));
        if !m.showbar || has_fullscreen {
            for win in [
                m.barwin,
                m.bartitlewin,
                m.barcenterwin,
                m.barclockwin,
                m.barkbwin,
                m.barrightwin,
            ] {
                self.place_cached(win, m.wx, m.by, 1, bh)?;
                self.set_mapped(win, false)?;
            }
            if mi == self.selmon {
                self.set_mapped(self.tray.window, false)?;
            }
            self.set_mapped(m.mpris_markerwin, false)?;
            self.unmap_finder_marker(mi)?;
            self.center_shown.borrow_mut()[mi] = false;
            return Ok(());
        }

        let b = self.barwidths(mi);
        let tray_w = self.tray_width(mi);
        let clock_text_w = self.metrics.text_width(&self.clock) + 2 * CLOCKPAD;
        let placement = place_bar(&BarLayoutInput {
            monitor_x: m.wx,
            monitor_w: m.ww,
            bar_y: m.by,
            bar_h: bh,
            gaps_ov: m.gaps.ov,
            widths: b,
            tray_width: tray_w,
            clock_text_width: clock_text_w,
            extra_left: self.clock_left_extra(mi),
            extra_right: self.clock_right_extra(mi),
        });

        self.place_cached(
            m.barwin,
            placement.tags.x,
            placement.tags.y,
            placement.tags.w as i32,
            placement.tags.h as i32,
        )?;
        self.set_mapped(m.barwin, true)?;

        self.place_cached(
            m.barkbwin,
            placement.kb.x,
            placement.kb.y,
            placement.kb.w as i32,
            placement.kb.h as i32,
        )?;
        self.set_mapped(m.barkbwin, true)?;

        self.place_cached(
            m.bartitlewin,
            placement.title.x,
            placement.title.y,
            placement.title.w as i32,
            placement.title.h as i32,
        )?;
        self.set_mapped(m.bartitlewin, true)?;

        let finder_center = mi == self.selmon && self.finder.is_active();
        let clipboard_center = mi == self.selmon && !finder_center && self.clipboard.is_active();
        let notification_center = mi == self.selmon
            && !finder_center
            && !clipboard_center
            && self.notification.is_center_active();
        let osd_center = mi == self.selmon
            && !finder_center
            && !clipboard_center
            && !notification_center
            && self.osd_active();
        let mut show_clock = if finder_center {
            if let Some((cx, cy, cw, ch)) = self.finder_place(mi) {
                self.place_cached(m.barcenterwin, cx, cy, cw as i32, ch as i32)?;
            }
            true
        } else if clipboard_center {
            if let Some((cx, cy, cw, ch)) = self.clipboard_place(mi) {
                self.place_cached(m.barcenterwin, cx, cy, cw as i32, ch as i32)?;
            }
            self.clipboard_place(mi).is_some()
        } else if notification_center {
            if let Some((cx, _width)) = self.clock_place(mi) {
                let (nw, nh) = self.notification.popup_size(bh);
                self.place_cached(m.barcenterwin, cx, m.by, nw as i32, nh as i32)?;
            }
            self.clock_place(mi).is_some()
        } else if osd_center {
            if let Some((cx, _cw)) = self.clock_place(mi) {
                let (ow, oh) = self.osd_size(bh);
                let ox = cx + (self.metrics.text_width(&self.clock) + 2 * CLOCKPAD - ow) / 2;
                self.place_cached(m.barcenterwin, ox, m.by, ow, oh)?;
            }
            self.clock_place(mi).is_some()
        } else {
            if let Some((cx, width)) = self.clock_place(mi) {
                self.place_cached(m.barcenterwin, cx, m.by, width, bh)?;
            }
            self.clock_place(mi).is_some()
        };
        let mut show_clock_text = false;
        if self.clock_text_over_center(mi) {
            if let Some((tx, tw)) = self.clock_text_place(mi) {
                self.place_cached(m.barclockwin, tx, m.by, tw, bh)?;
                show_clock_text = true;
            }
        }
        if self.monitor_fullscreen(mi) {
            show_clock = false;
            show_clock_text = false;
        }
        self.set_mapped(m.barcenterwin, show_clock)?;
        let was_shown = self.center_shown.borrow()[mi];
        if was_shown != show_clock {
            self.center_shown.borrow_mut()[mi] = show_clock;
            if show_clock {
                self.force_windows.borrow_mut().insert(m.barcenterwin);
                if notification_center {
                    self.notification_force.set(true);
                }
            }
        }
        // The text window is hidden while a notification owns the center window,
        // and while Finder or the clipboard has typed text in its query. When it
        // comes back it is mapped above the visualizer and forced to repaint its
        // backing pixels.
        let clock_text_was_shown = self.bar_mapped.borrow().contains(&m.barclockwin);
        self.set_mapped(m.barclockwin, show_clock_text)?;
        if show_clock_text && !clock_text_was_shown {
            self.force_windows.borrow_mut().insert(m.barclockwin);
            self.conn.configure_window(
                m.barclockwin,
                &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
            )?;
        }

        let right_h = if self.mpris_hovered && mi == self.selmon && self.mpris.present {
            bh * 2
        } else {
            bh
        };
        self.place_cached(
            m.barrightwin,
            placement.right.x,
            placement.right.y,
            placement.right.w as i32,
            right_h,
        )?;
        self.set_mapped(m.barrightwin, true)?;

        if mi == self.selmon {
            let tray_x = placement
                .tray
                .map(|r| r.x)
                .unwrap_or(placement.bar_right);
            self.place_cached(self.tray.window, tray_x, m.by, tray_w.max(1), bh)?;
            self.set_mapped(self.tray.window, tray_w > 0)?;
        }
        Ok(())
    }

    /// Put one monitor's bar windows back in the top layer, bottom-to-top.
    ///
    /// The bars are override-redirect, but X has no permanent "always on top"
    /// layer: any `StackMode::ABOVE` on a client (floating windows,
    /// `_NET_WM_STATE_ABOVE`, drag zones) or any map of a client window can
    /// bury them. Raising the whole group in creation order restores both the
    /// layer and the sections' relative stacking. The transparent center and
    /// the two markers go last so they stay above their neighbouring sections.
    fn raise_bar_layer(&self, mi: usize) -> Result {
        // Unmanaged OSDs and hintless popups must stay above clients too, but
        // the bar stays above them. The menu layers are restored at the end.
        self.raise_overlays();
        let m = &self.monitors[mi];
        for win in [
            m.barwin,
            m.bartitlewin,
            m.barkbwin,
            m.barrightwin,
            m.barcenterwin,
            m.barclockwin,
            if mi == self.selmon {
                self.tray.window
            } else {
                0
            },
            m.mpris_markerwin,
            m.finder_markerwin,
            m.dock.bg,
            m.dock.icons,
        ] {
            if win != 0 {
                self.conn.configure_window(
                    win,
                    &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                )?;
            }
        }
        // The dock trigger only exists to notice the pointer entering the
        // bottom gap so the real dock can appear. It must not eat clicks meant
        // for a client that happens to cover that gap (a floating window, for
        // example), so keep it at the very bottom of the root-child stack:
        // above the root, but below every client. X delivers a button press to
        // the topmost sibling under the pointer, so with nothing above it the
        // trigger still sees the crossing and the click reaches the client.
        if m.dock.trigger != 0 {
            self.conn.configure_window(
                m.dock.trigger,
                &ConfigureWindowAux::new().stack_mode(StackMode::BELOW),
            )?;
            // A PiP-as-wallpaper client fills the monitor and is itself a
            // normal root child.  A bare BELOW would put the trigger under
            // that client, so the dock could never receive hover events from
            // the bottom strip.  Put the trigger immediately above wallpaper
            // windows, while leaving it below ordinary application windows.
            for c in self.clients.iter().filter(|c| {
                c.mon == mi && c.below && c.sticky && self.is_visible(c)
            }) {
                self.conn.configure_window(
                    m.dock.trigger,
                    &ConfigureWindowAux::new()
                        .sibling(c.win)
                        .stack_mode(StackMode::ABOVE),
                )?;
            }
        }
        // The bar layer is rebuilt on every map, focus change and `_NET_WM_STATE_ABOVE`
        // client. Put menus back on top in the same pass, otherwise a menu is
        // immediately buried by the bar (or client) that caused the restack.
        self.raise_tray_menus();
        self.raise_popups();
        Ok(())
    }

    fn raise_bars(&self) -> Result {
        for mi in 0..self.monitors.len() {
            self.raise_bar_layer(mi)?;
        }
        Ok(())
    }

    /// True for root children this WM stacks itself, so stacking notifications
    /// for them must not trigger another `raise_bars()` round trip.
    fn is_our_window(&self, win: Window) -> bool {
        self.tray.window == win
            || self.tray_menus.borrow().contains(&win)
            || self.popup_windows.borrow().contains(&win)
            || self.overlay_windows.borrow().contains(&win)
            || self.supporting_wm_check == win
            || self.monitors.iter().any(|m| {
                [
                    m.barwin,
                    m.bartitlewin,
                    m.barkbwin,
                    m.barcenterwin,
                    m.barclockwin,
                    m.barrightwin,
                    m.mpris_markerwin,
                    m.finder_markerwin,
                    m.dock.trigger,
                    m.dock.bg,
                    m.dock.icons,
                ]
                .contains(&win)
            })
            || self
                .clients
                .iter()
                .any(|c| c.win == win || c.edge_wins.contains(&win))
    }

    /// Raise or restore the top-right bar and its volume marker relative to
    /// client windows. On hover the panel grows to two rows and can overlap a
    /// floating client, so while expanded it must sit on top of every window;
    /// otherwise the extra row is hidden and its controls cannot be clicked.
    ///
    /// Both windows select `EnterWindow`/`LeaveWindow`, so the order of the two
    /// configure requests matters. Raising the panel with a bare `ABOVE` first
    /// briefly puts it over the marker; X then reports a LeaveNotify on the
    /// marker and an EnterNotify on the panel, the hover flags flip, the next
    /// frame restacks again, and the marker flickers. Raise the marker first,
    /// then slide the panel in directly beneath it with a sibling-relative
    /// `BELOW`. When the order is already correct both requests are no-ops, so
    /// no crossing events are synthesized.
    fn stack_mpris_bar(&self, mi: usize, above: bool) -> Result {
        let m = &self.monitors[mi];
        if above {
            self.conn.configure_window(
                m.mpris_markerwin,
                &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
            )?;
            self.conn.configure_window(
                m.barrightwin,
                &ConfigureWindowAux::new()
                    .sibling(m.mpris_markerwin)
                    .stack_mode(StackMode::BELOW),
            )?;
            // An open menu stays on top of the expanded panel as well.
            self.raise_tray_menus();
            self.raise_popups();
        } else {
            // Restore the bar's place in the top layer. Lowering with a bare
            // `BELOW` would put the collapsed panel under *all* root children,
            // including clients, which is the opposite of always-on-top.
            self.raise_bar_layer(mi)?;
        }
        Ok(())
    }

    /// Keep the ARGB clock-bar window and its white marker above every other
    /// root child while Finder is open. The popup is an override-redirect
    /// extension of the clock bar, so it must follow the same top layer as the
    /// floating clients that the layout raises with `StackMode::ABOVE`.
    /// Something else was just raised above the Finder popup. On the next bar
    /// refresh `stack_finder()` must put it back on top.
    fn invalidate_finder_stacking(&self) {
        if self.finder.is_active()
            || self.clipboard.is_active()
            || self.notification.is_center_active()
        {
            for m in &self.monitors {
                m.finder_stacked.set(false);
            }
        }
    }

    fn stack_finder(&self, mi: usize, above: bool) -> Result {
        let m = &self.monitors[mi];
        // The `true` path runs on every popup frame; the cached flag keeps it
        // from issuing restacks (and crossing events) when nothing moved.
        // Lowering only runs on close, so always restore the whole layer.
        if above && m.finder_stacked.get() {
            return Ok(());
        }
        if above {
            let aux = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
            self.conn.configure_window(m.barcenterwin, &aux)?;
            if m.barclockwin != 0 {
                self.conn.configure_window(m.barclockwin, &aux)?;
            }
            if m.finder_markerwin != 0 {
                self.conn.configure_window(m.finder_markerwin, &aux)?;
            }
        } else {
            // Put the center window back in the bar layer instead of lowering
            // it below clients: a bare `BELOW` buries the normal clock too.
            self.raise_bar_layer(mi)?;
        }
        m.finder_stacked.set(above);
        Ok(())
    }

    /// dwm's `notification_update_wm_class`. Finder overrides a notification,
    /// and the history gets its own instance name while sharing `notify`.
    /// Only the center window changes class; the bar sections stay `dwm`.
    fn set_bar_class(&self, mi: usize) -> Result {
        let kind = self.center_kind(mi);
        if self.center_kind.borrow()[mi] == kind {
            return Ok(());
        }
        let class: &[u8] = match kind {
            CenterKind::Finder => b"finder\0finder\0",
            CenterKind::Clipboard => b"clipboard\0clipboard\0",
            CenterKind::Notification => b"notification\0notify\0",
            CenterKind::History => b"notification-history\0notify\0",
            CenterKind::Osd => b"state-notify\0state-notify\0",
            CenterKind::Dwm => b"dwm\0dwm\0",
        };
        self.conn
            .change_property8(
                PropMode::REPLACE,
                self.monitors[mi].barcenterwin,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                class,
            )?
            .check()?;
        self.center_kind.borrow_mut()[mi] = kind;
        Ok(())
    }

    /// Refreshes the center WM_CLASS after Finder or notification state changed.
    fn sync_center_class(&self) -> Result {
        for mi in 0..self.monitors.len() {
            self.set_bar_class(mi)?;
        }
        Ok(())
    }

    fn layout_mon(&self, mi: usize) -> Vec<(Window, Rect)> {
        self.layout_mon_with_count(mi, self.tiled_order_count(mi))
    }

    /// `layout_mon` when the caller already counted the tiled windows. The
    /// count drives the gaps, so this avoids recomputing `tiled_order` three
    /// or four times per monitor per layout pass.
    fn layout_mon_with_count(&self, mi: usize, n: usize) -> Vec<(Window, Rect)> {
        let mut out = Vec::new();
        let vis: HashSet<Window> = self.tiled_order(mi).into_iter().collect();
        let gaps = self.effective_gaps_for(mi, n);
        if let Some(tree) = &self.monitors[mi].tree {
            tree.layout(self.tile_area_for(mi, n), &vis, &gaps, &mut out);
        }
        out
    }

    fn monitor_at(&self, x: i32, y: i32) -> usize {
        self.monitors
            .iter()
            .position(|m| m.rect.contains(x, y))
            .unwrap_or(0)
    }

    fn screen_rect(&self) -> Result<Rect> {
        let geom = self.conn.get_geometry(self.root)?.reply()?;
        Ok(Rect {
            x: 0,
            y: 0,
            w: geom.width as u32,
            h: geom.height as u32,
        })
    }

    fn query_monitor_rects(&self) -> Result<Vec<Rect>> {
        let screen = self.screen_rect()?;
        let reply = randr::get_monitors(&self.conn, self.root, true)?.reply()?;
        let mut rects: Vec<Rect> = reply
            .monitors
            .iter()
            .map(|m| {
                // Clamp RandR monitor rect to actual screen geometry
                // (same fix as monitor_rects() in main.rs)
                let sx = screen.x as i32;
                let sy = screen.y as i32;
                let sw = screen.w as i32;
                let sh = screen.h as i32;
                let mx = m.x as i32;
                let my = m.y as i32;
                let mw = m.width as i32;
                let mh = m.height as i32;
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

    fn new_monitor(rect: Rect) -> Monitor {
        Monitor {
            wx: rect.x,
            wy: rect.y,
            ww: rect.w as i32,
            wh: rect.h as i32,
            by: 0,
            rect,
            tree: None,
            gaps: Gaps {
                oh: config::GAPPOH,
                ov: config::GAPPOV,
                ih: config::GAPPIH,
                iv: config::GAPPIV,
            },
            tagset: [1, 1],
            seltags: 0,
            curtag: 1,
            prevtag: 1,
            showbar: true,
            showbars: [true; TAGS + 1],
            sel: None,
            barwin: 0,
            bartitlewin: 0,
            barkbwin: 0,
            barcenterwin: 0,
            barclockwin: 0,
            barrightwin: 0,
            mpris_markerwin: 0,
            finder_markerwin: 0,
            colormap: 0,
            finder_marker_stacked: Cell::new(false),
            finder_marker_pos: Cell::new(None),
            finder_stacked: Cell::new(false),
            dock: crate::dock::DockPane::default(),
        }
    }

    /// Reinitializes monitor geometry and bar placement after resolution or
    /// monitor layout changes (e.g. xrandr), similar to dwm's updategeom().
    fn updategeom(&mut self) -> Result {
        let new_rects = self.query_monitor_rects()?;
        let same = new_rects.len() == self.monitors.len()
            && new_rects
                .iter()
                .zip(&self.monitors)
                .all(|(r, m)| *r == m.rect);
        if same {
            return Ok(());
        }

        if self.finder.is_active() {
            let _ = self.finder_close();
        }
        if self.clipboard.is_active() {
            let _ = self.clipboard_close();
        }

        while self.monitors.len() > new_rects.len() {
            let old = self.monitors.len() - 1;
            let target = 0usize.min(self.monitors.len().saturating_sub(2));
            let moved: Vec<Window> = self
                .clients
                .iter()
                .filter(|c| c.mon == old)
                .map(|c| c.win)
                .collect();
            for win in moved {
                if let Some(ci) = self.client_index_of(win) {
                    self.monitors[old].tree =
                        self.monitors[old].tree.take().and_then(|t| t.remove(win));
                    if self.monitors[old].sel == Some(win) {
                        self.monitors[old].sel = None;
                    }
                    let area = self.tile_area(target);
                    let tags = self.tags_of(target);
                    {
                        let t = &mut self.monitors[target];
                        t.tree = Some(tree::append(t.tree.take(), win, area));
                        if t.sel.is_none() {
                            t.sel = Some(win);
                        }
                    }
                    self.clients[ci].mon = target;
                    self.clients[ci].tags = tags;
                    let _ = self.set_client_desktop(win, tags);
                    let _ = self.set_rwm_monitor(win, target);
                }
            }
            self.destroy_monitor_ui(old);
            self.monitors.pop();
            self.mpris_bar_raised.borrow_mut().pop();
            self.center_shown.borrow_mut().pop();
            self.center_kind.borrow_mut().pop();
        }

        while self.monitors.len() < new_rects.len() {
            let rect = new_rects[self.monitors.len()];
            self.monitors.push(Self::new_monitor(rect));
            self.mpris_bar_raised.borrow_mut().push(false);
            self.center_shown.borrow_mut().push(false);
            self.center_kind.borrow_mut().push(CenterKind::Dwm);
            let mi = self.monitors.len() - 1;
            self.create_monitor_ui(mi)?;
        }

        for (mi, rect) in new_rects.into_iter().enumerate() {
            let m = &mut self.monitors[mi];
            m.rect = rect;
            m.wx = rect.x;
            m.wy = rect.y;
            m.ww = rect.w as i32;
            m.wh = rect.h as i32;
        }

        // Clamp and follow the pointer to a valid monitor after reconfiguration.
        let pointer = self.conn.query_pointer(self.root)?.reply()?;
        let pointer_mon = self
            .monitor_at(pointer.root_x as i32, pointer.root_y as i32)
            .min(self.monitors.len().saturating_sub(1));
        self.selmon = pointer_mon;
        for mi in 0..self.monitors.len() {
            self.ensure_sel(mi);
        }

        // Force a full bar redraw/reposition after geometry changes.
        self.bar_drawn.borrow_mut().clear();
        self.clock_drawn.borrow_mut().clear();
        self.dock_drawn.borrow_mut().clear();
        self.geom_cache.borrow_mut().clear();
        self.bar_dirty = true;
        for c in &self.clients {
            let _ = self.set_rwm_monitor(c.win, c.mon);
        }
        self.arrange()
    }

    /// Picks the first visible client on `mi` when the selection is hidden.
    fn ensure_sel(&mut self, mi: usize) {
        let current = self.monitors[mi].sel.map(|w| w as u64);
        // Build ClientState slice with pre-computed visibility
        let client_count = self.clients.len();
        let mut states = Vec::with_capacity(client_count);
        let mut visibilities = Vec::with_capacity(client_count);
        for c in &self.clients {
            states.push(crate::core::policy::ClientState {
                win: c.win as u64,
                mon: c.mon,
                pip_wallpaper: c.pip_wallpaper,
                fullscreen: c.fullscreen,
            });
            visibilities.push(policy_is_visible(c.sticky, c.tags, self.tags_of(c.mon), c.hidden));
        }
        let keep = should_keep_current_selection(
            current, &states, mi, |idx, _s| visibilities[idx]
        );
        if !keep {
            self.monitors[mi].sel = self.stack_order(mi).first().copied();
        }
    }

    /// Whether an EnterNotify on `win` should leave the current selection
    /// alone. Tiled clients behind a fullscreen stack are unmapped, so the
    /// pointer can only ever cross the fullscreen window on top. Letting that
    /// crossing reset the selection would undo an explicit focus (Alt+Tab or
    /// the just-mapped client we are about to fullscreen). A mapped floating
    /// overlay is above the stack, though, so moving onto the fullscreen
    /// client from one should still select it.
    fn keep_selection_entering_fullscreen(&self, win: Window, mon: usize) -> bool {
        if self.selmon != mon
            || !self
                .clients
                .iter()
                .any(|c| c.win == win && c.fullscreen && c.mon == mon)
        {
            return false;
        }
        let Some(sel) = self.monitors[mon].sel else {
            return false;
        };
        let Some(sel_client) = self
            .client_index_of(sel)
            .and_then(|idx| self.clients.get(idx))
        else {
            return false;
        };
        if sel_client.mon != mon || !self.is_visible(sel_client) {
            return false;
        }
        let mapped = self
            .client_maps
            .borrow()
            .get(&sel)
            .is_some_and(|state| state.mapped);
        sel_client.fullscreen || !mapped
    }

    /// Selects the monitor currently under the pointer, as requested for
    /// workspace-changing keybinds in multi-monitor setups.
    fn sync_selmon_to_pointer(&mut self) -> Result {
        let p = self.conn.query_pointer(self.root)?.reply()?;
        self.activate_monitor_at(p.root_x as i32, p.root_y as i32)
    }

    /// Makes `mi` the selected monitor and focuses its selected client. This is
    /// used when the pointer crosses to another monitor so a window focused on
    /// the previous monitor no longer stays focused.
    fn activate_monitor_at(&mut self, x: i32, y: i32) -> Result {
        let mi = self.monitor_at(x, y);
        if mi == self.selmon {
            return Ok(());
        }
        self.selmon = mi;
        self.ensure_sel(mi);
        self.focus()?;
        self.bar_dirty = true;
        Ok(())
    }

    fn update_client_list(&self) -> Result {
        let wins: Vec<u32> = self.clients.iter().map(|c| c.win).collect();
        self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms.net_client_list,
            AtomEnum::WINDOW,
            &wins,
        )?;
        Ok(())
    }

    fn update_client_list_stacking(&self) -> Result {
        // Bottom to top: reverse of clients list? clients is newest-first in our model;
        // stacking order in our model is roughly that order on top; for simplicity use clients order reversed
        let wins: Vec<u32> = self.clients.iter().rev().map(|c| c.win).collect();
        self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms.net_client_list_stacking,
            AtomEnum::WINDOW,
            &wins,
        )?;
        Ok(())
    }

    fn update_active_window(&self) -> Result {
        let sel = self
            .monitors
            .get(self.selmon)
            .and_then(|m| m.sel)
            .unwrap_or(0);
        self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms.net_active_window,
            AtomEnum::WINDOW,
            &[sel],
        )?;
        Ok(())
    }

    fn set_client_desktop(&self, win: Window, tags: u32) -> Result {
        let desk = if tags == 0 || tags == !0 {
            // treat all-set or invalid as sticky
            0xFFFFFFFFu32
        } else if tags.count_ones() != 1 {
            0xFFFFFFFFu32
        } else {
            tags.trailing_zeros()
        };
        if desk == 0xFFFFFFFF || desk < TAG_COUNT {
            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                win,
                self.atoms.net_wm_desktop,
                AtomEnum::CARDINAL,
                &[desk],
            );
        }
        Ok(())
    }

    fn update_workarea(&self) -> Result {
        let mut data: Vec<u32> = Vec::new();
        for m in &self.monitors {
            let wa = self.work_area_for_monitor(m);
            data.push(wa.x.max(0) as u32);
            data.push(wa.y.max(0) as u32);
            data.push(wa.w);
            data.push(wa.h);
        }
        self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms.net_workarea,
            AtomEnum::CARDINAL,
            &data,
        )?;
        Ok(())
    }

    fn work_area_for_monitor(&self, m: &Monitor) -> Rect {
        // Reuse the bar-adjusted geometry set by `update_bar_pos()` so the
        // EWMH workarea matches exactly the tiled region windows receive.
        // This fixes the floating-bar gap leak: for FLOATBAR+TOPBAR the bar
        // starts at `m.gaps.oh` (14 px) and the workarea must begin at the
        // bar's bottom edge, not at `bar_h()` from the screen top.
        let mut wa = if m.showbar {
            Rect {
                x: m.rect.x,
                y: m.wy,
                w: m.rect.w,
                // Guard against underflow on extremely small screens: clamp
                // `m.wh` (which could be negative if bar+gap > screen_h) so
                // the cast to `u32` never wraps to a huge value.
                h: m.wh.max(0) as u32,
            }
        } else {
            m.rect
        };
        // Heuristic STRUT application: only apply left to leftmost monitor, right to rightmost, etc.
        let min_x = self.monitors.iter().map(|mm| mm.rect.x).min().unwrap_or(0);
        let max_x = self
            .monitors
            .iter()
            .map(|mm| mm.rect.x + mm.rect.w as i32)
            .max()
            .unwrap_or(0);
        let min_y = self.monitors.iter().map(|mm| mm.rect.y).min().unwrap_or(0);
        let max_y = self
            .monitors
            .iter()
            .map(|mm| mm.rect.y + mm.rect.h as i32)
            .max()
            .unwrap_or(0);
        let is_leftmost = m.rect.x == min_x;
        let is_rightmost = (m.rect.x + m.rect.w as i32) == max_x;
        let is_topmost = m.rect.y == min_y;
        let is_bottommost = (m.rect.y + m.rect.h as i32) == max_y;
        // Apply STRUTs from the value cached when the client was managed (or
        // last sent a PropertyNotify), so this stays round-trip free.
        for c in &self.clients {
            if let Some(v) = c.strut {
                let left = v[0] as i32;
                let right = v[1] as i32;
                let top = v[2] as i32;
                let bottom = v[3] as i32;
                if is_leftmost && left > 0 {
                    wa.x = wa.x.max(m.rect.x + left);
                }
                if is_topmost && top > 0 {
                    wa.y = wa.y.max(m.rect.y + top);
                }
                let right_edge = if is_rightmost && right > 0 {
                    (m.rect.x + m.rect.w as i32 - right).min(wa.x + wa.w as i32)
                } else {
                    wa.x + wa.w as i32
                };
                let bottom_edge = if is_bottommost && bottom > 0 {
                    (m.rect.y + m.rect.h as i32 - bottom).min(wa.y + wa.h as i32)
                } else {
                    wa.y + wa.h as i32
                };
                wa.w = (right_edge - wa.x).max(0) as u32;
                wa.h = (bottom_edge - wa.y).max(0) as u32;
            }
        }
        wa
    }

    /// Sets X input focus and remembers what rwm intended. FocusIn events on
    /// another window are then a reliable signal that somebody moved the
    /// keyboard behind our back, instead of being indistinguishable from a
    /// focus change rwm itself requested.
    fn set_focus_window(&mut self, win: Window, revert_to: InputFocus) -> Result {
        self.conn.set_input_focus(revert_to, win, CURRENT_TIME)?;
        self.intended_focus = Some(win);
        Ok(())
    }

    /// dwm's `focus()`: gives the selected window of the selected monitor the
    /// focus border colour and every other window the normal one.
    fn focus(&mut self) -> Result {
        // PiP is a visible wallpaper client, not an interactive WM client.
        // Normalize stale selection here as well as in arrange(), since focus
        // can be called directly after a client or workspace event.
        self.ensure_sel(self.selmon);
        let sel = self.monitors[self.selmon].sel;
        // Only the window that loses the selection and the one that gains it
        // need a new border. Sending one request per client made every
        // arrange() O(clients) X round-trips even when nothing changed.
        if self.focus_border != sel {
            if let Some(old) = self.focus_border {
                self.conn.change_window_attributes(
                    old,
                    &ChangeWindowAttributesAux::new().border_pixel(config::COL_NORM_BORDER),
                )?;
            }
            if let Some(new) = sel {
                self.conn.change_window_attributes(
                    new,
                    &ChangeWindowAttributesAux::new().border_pixel(config::COL_SEL_BORDER),
                )?;
            }
            self.focus_border = sel;
        }
        // Finder owns keyboard focus while it is modal. Layout and mapping work
        // may still update the selection and border colours, but must not hand
        // X input focus to a client behind the popup.
        if self.finder.is_active() || self.clipboard.is_active() {
            self.conn.flush()?;
            let _ = self.update_active_window();
            return Ok(());
        }
        let target = sel.unwrap_or(self.root);
        let mut focus_target = target;
        if sel.is_some_and(|w| {
            self.client_index_of(w)
                .is_some_and(|idx| self.clients[idx].hidden)
        }) {
            // Iconified windows are unmapped; X would refuse to focus them.
            // Drop the stale selection so _NET_ACTIVE_WINDOW does not name one.
            self.monitors[self.selmon].sel = None;
            focus_target = self.root;
        } else if let Some(win) = sel {
            if let Some(c) = self
                .client_index_of(win)
                .and_then(|idx| self.clients.get(idx))
            {
                if c.take_focus {
                    let ev = ClientMessageEvent::new(
                        32,
                        win,
                        self.atoms.wm_protocols,
                        [self.atoms.wm_take_focus, CURRENT_TIME, 0, 0, 0],
                    );
                    let _ = self.conn.send_event(false, win, EventMask::NO_EVENT, ev);
                }
                // If client does not want input and doesn't use take_focus, avoid focusing it
                if !c.wants_input && !c.take_focus {
                    focus_target = self.root;
                } else {
                    focus_target = win;
                }
            }
        } else {
            focus_target = self.root;
        }
        // RevertToParent, not PointerRoot: if a client is unmapped while it is
        // focused, PointerRoot silently hands the keyboard to whatever window
        // happens to be under the mouse. That leaves the border and
        // _NET_ACTIVE_WINDOW on the old client while picom sees another window
        // focused, which is exactly the overlap/Alt+Tab focus-loss symptom.
        self.set_focus_window(focus_target, InputFocus::PARENT)?;
        // Clear urgency/demands_attention on focused client
        if let Some(win) = sel {
            if let Some(idx) = self.client_index_of(win) {
                if self.clients[idx].demands_attention || self.clients[idx].urgent {
                    self.clients[idx].demands_attention = false;
                    self.clients[idx].urgent = false;
                    let _ = self.sync_client_wm_state(&self.clients[idx]);
                }
            }
        }
        let _ = self.update_active_window();
        self.conn.flush()?;
        Ok(())
    }

    /// True when `win` is `ancestor` or one of its descendants. A client is
    /// allowed to move focus into its own input widget; that is still focus on
    /// the selected client as far as the WM and compositor are concerned.
    fn focus_within(&self, win: Window, ancestor: Window) -> Result<bool> {
        if win == ancestor {
            return Ok(true);
        }
        if win == NONE || ancestor == NONE || ancestor == self.root {
            return Ok(false);
        }
        let mut cur = win;
        // Bound the walk so a malicious child cannot keep us in the loop.
        for _ in 0..32 {
            let Ok(reply) = self.conn.query_tree(cur)?.reply() else {
                return Ok(false);
            };
            let parent = reply.parent;
            if parent == ancestor {
                return Ok(true);
            }
            if parent == NONE || parent == self.root {
                return Ok(false);
            }
            cur = parent;
        }
        Ok(false)
    }

    /// Reassert the selection when X input focus ends up somewhere rwm did not
    /// ask for. A client can call XSetInputFocus itself (some toolkits do on a
    /// pointer crossing) and an obscured window can keep the keyboard while
    /// rwm's border still claims another window is focused. Listening for
    /// FocusIn is what makes the visible focus state match the real one.
    fn focus_in(&mut self, _e: &FocusInEvent) -> Result {
        if self.finder.is_active()
            || self.clipboard.is_active()
            || self.notification.has_input_focus()
        {
            return Ok(());
        }
        let Some(intended) = self.intended_focus else {
            return Ok(());
        };
        // x11rb's FocusInEvent only carries the ancestor that reported the
        // crossing; ask the server for the real focus window (including a
        // child a client focused itself).
        let actual = self.conn.get_input_focus()?.reply()?.focus;
        if actual == intended || self.focus_within(actual, intended)? {
            return Ok(());
        }
        // XEMBED tray icons and the notification/Finder bar surface are
        // legitimate focus owners that do not change the client selection.
        if self.tray.contains(actual)
            || self.monitors.iter().any(|m| {
                m.barcenterwin == actual
                    || m.barclockwin == actual
                    || m.finder_markerwin == actual
                    || m.barwin == actual
            })
        {
            return Ok(());
        }
        if self.monitors[self.selmon].sel.is_some() {
            self.focus()?;
        }
        Ok(())
    }

    /// Record the initial X map state of a client we just adopted.
    fn track_client(&self, win: Window, mapped: bool) {
        self.client_maps.borrow_mut().insert(
            win,
            MapTracking {
                mapped,
                pending_unmaps: 0,
                published_iconic: None,
            },
        );
    }

    /// Unmap a client ourselves, counting the UnmapNotify it will generate so
    /// the event handler does not mistake it for the client withdrawing. X
    /// emits no event when the window is already unmapped, so only count (and
    /// send) when we believe it is mapped. Either way the client is iconic:
    /// the reason for the unmap (tag switch, fullscreen, iconify) does not
    /// change what panels must show.
    fn wm_unmap(&self, win: Window) -> Result {
        let send = {
            let mut maps = self.client_maps.borrow_mut();
            let Some(state) = maps.get_mut(&win) else {
                self.conn.unmap_window(win)?;
                return Ok(());
            };
            state.unmap()
        };
        if send {
            if let Err(err) = self.conn.unmap_window(win) {
                if let Some(state) = self.client_maps.borrow_mut().get_mut(&win) {
                    state.pending_unmaps = state.pending_unmaps.saturating_sub(1);
                }
                return Err(err.into());
            }
        }
        self.sync_map_state(win)
    }

    /// Map a visible client. Keep any pending unmap count: even after we remap,
    /// the earlier UnmapNotify can still be waiting in the event queue and
    /// must still be attributed to the WM, not to the client.
    fn wm_map(&self, win: Window) -> Result {
        let send = {
            let mut maps = self.client_maps.borrow_mut();
            match maps.get_mut(&win) {
                Some(state) => {
                    let was_mapped = state.mapped;
                    state.map();
                    !was_mapped
                }
                None => true,
            }
        };
        // Publish NormalState and clear _NET_WM_STATE_HIDDEN before MapWindow.
        // This keeps clients from receiving a map request while they are still
        // marked iconic by the WM.
        self.sync_map_state(win)?;

        // X already has the window mapped; a second MapWindow would only be a
        // redundant round-trip on every layout pass.
        if send {
            self.conn.map_window(win)?;
        }
        Ok(())
    }

    /// Consume one server-generated UnmapNotify. Returns true when it was
    /// caused by the client (rather than by an UnmapWindow request of ours) and
    /// the client was believed mapped at the time.
    fn consume_client_unmap(&self, win: Window) -> bool {
        let withdrawn = {
            let mut maps = self.client_maps.borrow_mut();
            let Some(state) = maps.get_mut(&win) else {
                return false;
            };
            state.consume_unmap()
        };
        if withdrawn {
            let _ = self.sync_map_state(win);
        }
        withdrawn
    }

    /// A client sent an ICCCM synthetic UnmapNotify to withdraw `win`. It is a
    /// withdrawal even when the window was already unmapped by a tag switch,
    /// where X emits no event for the client's own unmap. Keeping the client
    /// hidden is what stops the next arrange() from mapping an empty frame.
    fn client_withdraw(&mut self, win: Window) -> Result {
        if let Some(state) = self.client_maps.borrow_mut().get_mut(&win) {
            state.withdraw();
        }
        self.set_hidden(win, true)?;
        self.arrange()?;
        Ok(())
    }

    /// Unmap a client that is not visible on the current tag set.
    ///
    /// Drop the cached geometry for every hidden client, fullscreen ones
    /// included. Games often resize their render buffer on `UnmapNotify` or
    /// when they remap; without a fresh configure and synthetic
    /// `ConfigureNotify` on the way back, they keep the smaller tile size while
    /// the X window itself is fullscreen, leaving black borders. The reconfigure
    /// always uses the fullscreen geometry, so it cannot shrink the client out
    /// of fullscreen.
    fn unmap_hidden_client(&self, c: &Client) -> Result {
        self.geom_cache.borrow_mut().remove(&c.win);
        self.wm_unmap(c.win)
    }

    /// True when the WM currently keeps `win` unmapped, whatever the reason:
    /// an explicit iconify, a tag switch, a fullscreen client covering it, or
    /// a withdraw by the client itself. This is the state panels must see.
    fn is_iconic(&self, win: Window) -> bool {
        !self
            .client_maps
            .borrow()
            .get(&win)
            .is_some_and(|s| s.mapped)
    }

    /// Publish ICCCM `WM_STATE`. Panels use IconicState to show a client as
    /// minimized, so unmapping the X window alone is not enough to be iconic.
    /// Every unmap is iconic, not just Super+H: the property follows the map
    /// state we actually asked X for, not the explicit iconify flag.
    fn sync_wm_state(&self, c: &Client) -> Result {
        let iconic = self.is_iconic(c.win);
        let state = if iconic {
            WM_STATE_ICONIC
        } else {
            WM_STATE_NORMAL
        };
        self.conn.change_property32(
            PropMode::REPLACE,
            c.win,
            self.atoms.wm_state,
            self.atoms.wm_state,
            &[state, 0], // state, icon_window (None)
        )?;
        if let Some(s) = self.client_maps.borrow_mut().get_mut(&c.win) {
            s.published_iconic = Some(iconic);
        }
        Ok(())
    }

    /// Republish `WM_STATE` and `_NET_WM_STATE` after a map or unmap. Repeated
    /// layout passes write nothing until the published value changes.
    fn sync_map_state(&self, win: Window) -> Result {
        let iconic = self.is_iconic(win);
        if self
            .client_maps
            .borrow()
            .get(&win)
            .is_some_and(|s| s.published_iconic == Some(iconic))
        {
            return Ok(());
        }
        if let Some(c) = self
            .client_index_of(win)
            .and_then(|idx| self.clients.get(idx))
        {
            self.sync_wm_state(c)?;
            self.sync_client_wm_state(c)?;
        }
        Ok(())
    }

    /// Flip a client's hidden state, keeping the restore stack and both state
    /// properties in sync. Callers run `arrange()` afterwards to apply mapping.
    fn set_hidden(&mut self, win: Window, hidden: bool) -> Result {
        self.dock_dirty = true;
        let Some(idx) = self.client_index_of(win) else {
            return Ok(());
        };
        if self.clients[idx].hidden == hidden {
            return Ok(());
        }
        self.clients[idx].hidden = hidden;
        self.iconified_stack.retain(|&w| w != win);
        if hidden {
            self.iconified_stack.push(win);
        }
        let mi = self.clients[idx].mon;
        let c = &self.clients[idx];
        let _ = self.sync_client_wm_state(c);
        let _ = self.sync_map_state(win);
        self.dock_reveal(mi);
        Ok(())
    }

    /// Super+H: iconify the focused client. `arrange()` then unmaps it, lets its
    /// tile collapse and focuses the next visible client on the same monitor.
    /// A fullscreen window cannot be iconified until it leaves fullscreen.
    fn iconify(&mut self) -> Result {
        let Some(win) = self.monitors[self.selmon].sel else {
            return Ok(());
        };
        if let Some(idx) = self.client_index_of(win) {
            if self.clients[idx].fullscreen {
                return Ok(());
            }
        }
        self.set_hidden(win, true)?;
        self.arrange()
    }

    /// Map a hidden client, switching to its tag and monitor when needed so the
    /// restored window is actually on screen, then select and focus it.
    fn restore_client(&mut self, win: Window) -> Result {
        let Some((mi, tags)) = self
            .clients
            .iter()
            .find(|c| c.win == win)
            .map(|c| (c.mon, c.tags & TAGMASK))
        else {
            return Ok(());
        };
        self.set_hidden(win, false)?;
        self.selmon = mi;
        self.monitors[mi].sel = Some(win);
        if tags != 0 && tags != self.tags_of(mi) {
            // view() arranges and focuses the selection we just set.
            return self.view(tags);
        }
        self.arrange()
    }

    /// Super+Shift+H: restore the most recently iconified client on the current
    /// monitor's tag set. Hidden clients on other workspaces are left on the
    /// stack; pressing the key here must not jump to their tag or monitor.
    fn deiconify(&mut self) -> Result {
        let mi = self.selmon;
        let tags = self.tags_of(mi);
        let Some(pos) = self.iconified_stack.iter().rposition(|&win| {
            self.client_index_of(win).is_some_and(|idx| {
                let c = &self.clients[idx];
                c.hidden && c.mon == mi && c.tags & tags != 0
            })
        }) else {
            return Ok(());
        };
        let win = self.iconified_stack.remove(pos);
        self.set_hidden(win, false)?;
        self.monitors[mi].sel = Some(win);
        self.arrange()
    }

    fn apply_layout(&mut self) -> Result {
        let mut boxes: Vec<(Window, Rect, bool)> = Vec::new();
        // Every visible fullscreen client covers its own monitor. They form a
        // per-monitor stack, not a single owner: a second fullscreen request
        // must not unmap the older one. Monitors are independent, so monitor 1
        // and monitor 2 can each have their own fullscreen stack.
        let fullscreen: Vec<Vec<(usize, Window)>> = (0..self.monitors.len())
            .map(|mi| self.fullscreen_windows(mi))
            .collect();
        let fs_on = |mi: usize| fullscreen.get(mi).is_some_and(|v| !v.is_empty());

        for mi in 0..self.monitors.len() {
            self.resize_bar_win(mi)?;
            if fs_on(mi) {
                let mrect = self.monitors[mi].rect;
                let frect = Rect {
                    x: mrect.x,
                    y: mrect.y,
                    w: mrect.w,
                    h: mrect.h,
                };
                for &(fidx, fwin) in &fullscreen[mi] {
                    let (rect, changed) = self.place_client(&self.clients[fidx], frect)?;
                    self.clients[fidx].geom = rect;
                    boxes.push((fwin, rect, changed));
                }
                continue;
            }
            for (win, r) in self.layout_mon(mi) {
                let Some(idx) = self.client_index_of(win) else {
                    continue;
                };
                let (rect, changed) = self.place_client(&self.clients[idx], r)?;
                self.clients[idx].geom = rect;
                boxes.push((win, rect, changed));
            }
        }

        // Oldest first, so the newest floating window ends up on top. Floating
        // windows are placed on fullscreen monitors too: an overlay opened
        // after the last fullscreen request must stay above it.
        let floating: Vec<(usize, Rect)> = self
            .clients
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, c)| c.floating && !fs_on(c.mon) && self.is_visible(c))
            .map(|(i, c)| (i, c.geom))
            .collect();
        for (idx, geom) in floating {
            let (rect, changed) = self.place_client(&self.clients[idx], geom)?;
            self.clients[idx].geom = rect;
            boxes.push((self.clients[idx].win, rect, changed));
        }
        // A tiled client being moved is visible, but its leaf is hidden from
        // layout_mon() so its siblings take the whole workspace. Keep its
        // zones at the last dragged position without reconfiguring the client.
        for c in self
            .clients
            .iter()
            .filter(|c| c.dragging && self.is_visible(c) && !fs_on(c.mon))
        {
            boxes.push((c.win, c.geom, false));
        }

        // On a fullscreen monitor only fullscreen clients are mapped. PiP,
        // floating overlays, and tiled windows all stay hidden behind the
        // fullscreen stack until fullscreen ends.
        // `view()` changes the tag set before `arrange()` runs, so windows from
        // the tag we just switched away from are no longer "visible" here and
        // must not be left mapped on top of the fullscreen stack.
        let shown_on = |c: &Client| {
            let owner = fullscreen
                .get(c.mon)
                .and_then(|stack| stack.first().map(|(_, w)| *w));
            self.is_visible(c)
                && Self::map_allowed(c.win, c.floating, c.fullscreen, c.fs_hidden, owner)
        };
        // Map the newly visible windows before unmapping the old ones, so a
        // workspace switch never leaves an empty frame in between.
        for c in self.clients.iter().filter(|c| shown_on(c)) {
            self.wm_map(c.win)?;
        }
        for c in self.clients.iter().filter(|c| !shown_on(c)) {
            self.unmap_hidden_client(c)?;
        }
        let placed: HashMap<Window, (Rect, bool)> = boxes
            .iter()
            .map(|&(w, r, changed)| (w, (r, changed)))
            .collect();
        for idx in 0..self.clients.len() {
            let win = self.clients[idx].win;
            match placed.get(&win) {
                Some(&(r, changed)) => {
                    let zones = self.clients[idx].edge_wins;
                    let restack =
                        changed || self.clients[idx].floating || self.clients[idx].dragging;
                    self.place_edge_zones(zones, win, r, restack)?;
                }
                None => {
                    for zone in self.clients[idx].edge_wins {
                        self.conn.unmap_window(zone)?;
                        self.mapped_zones.borrow_mut().remove(&zone);
                        self.geom_cache.borrow_mut().remove(&zone);
                    }
                }
            }
        }
        // Restack overlay clients in the order they last asked to be on top:
        // adoption, Super+W or a fullscreen request all take a new token. A
        // dialog opened while a window is fullscreen sits above it; the next
        // fullscreen request covers the dialog again. Older fullscreen clients
        // stay mapped underneath at monitor size, so no client is unmapped just
        // because another one went fullscreen.
        // Exclude below-flagged windows (e.g., PiP-as-wallpaper) from being raised.
        let mut raised: Vec<(u64, Window)> = self
            .clients
            .iter()
            .filter(|c| (c.floating || c.fullscreen) && !c.below && self.is_visible(c))
            .map(|c| (c.stack_seq, c.win))
            .collect();
        raised.sort_unstable_by_key(|(seq, _)| *seq);
        for (_, win) in raised {
            self.conn
                .configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
        }
        // The pass above puts floating clients above their own resize zones,
        // so put the zones back directly over them.
        // Skip below-flagged windows (PiP-as-wallpaper has no resize zones anyway).
        for c in self
            .clients
            .iter()
            .filter(|c| c.floating && !c.below && self.is_visible(c))
        {
            if let Some(&(r, _)) = placed.get(&c.win) {
                self.place_edge_zones(c.edge_wins, c.win, r, true)?;
            }
        }
        // Floating windows, drag zones and mapped clients are all raised into
        // the root child stack above. Restore the bar layer after them.
        self.raise_bars()?;
        self.invalidate_finder_stacking();
        self.conn.flush()?;
        Ok(())
    }

    /// Puts the hover zones of `win` over its outer box `r`, each directly above
    /// the window so that other windows still stack over it correctly. A
    /// fullscreen window has no frame to grab, so its zones are unmapped
    /// instead of covering the screen edge and swallowing the app's clicks.
    fn place_edge_zones(&self, zones: [Window; 8], win: Window, r: Rect, restack: bool) -> Result {
        let mut mapped = self.mapped_zones.borrow_mut();
        if self
            .client_index_of(win)
            .is_some_and(|idx| self.clients[idx].fullscreen || self.clients[idx].pip_wallpaper)
        {
            for zone in zones {
                if mapped.remove(&zone) {
                    self.conn.unmap_window(zone)?;
                }
                self.geom_cache.borrow_mut().remove(&zone);
            }
            return Ok(());
        }
        let rects = tree::edge_zones(
            r,
            config::RESIZE_OUTER_PX,
            config::RESIZE_INNER_PX,
            config::RESIZE_CORNER_PX,
        );
        let thickness = (config::RESIZE_INNER_PX + config::RESIZE_OUTER_PX).max(1) as u32;
        for (i, (zone, z)) in zones.iter().zip(rects).enumerate() {
            let changed = self.configure_cached(*zone, z.x, z.y, z.w as i32, z.h as i32, None)?;
            if changed && i >= 4 {
                self.shape_corner_zone(*zone, z, thickness, i - 4);
            }
            if changed || restack || !mapped.contains(zone) {
                self.conn.configure_window(
                    *zone,
                    &ConfigureWindowAux::new()
                        .sibling(win)
                        .stack_mode(StackMode::ABOVE),
                )?;
            }
            if changed || !mapped.contains(zone) {
                self.conn.map_window(*zone)?;
                mapped.insert(*zone);
            }
        }
        Ok(())
    }

    /// Cuts the inner corner off a corner hover box along the diagonal joining
    /// its two side zones. The whole remainder out to the physical corner stays
    /// hoverable, so the two-axis resize works on the corner itself and gives a
    /// large grip instead of a tiny corner hit target.
    fn shape_corner_zone(&self, zone: Window, z: Rect, thickness: u32, corner: usize) {
        let rows = tree::corner_zone_rows(z.w, z.h, thickness, corner);
        let rects: Vec<Rectangle> = rows
            .iter()
            .map(|r| Rectangle {
                x: r.x as i16,
                y: r.y as i16,
                width: r.w as u16,
                height: r.h as u16,
            })
            .collect();
        // The shape extension is optional; without it the corner stays square
        // and resize still works, so a failure here is not fatal.
        if let Ok(cookie) = self.conn.shape_rectangles(
            SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            zone,
            0,
            0,
            &rects,
        ) {
            let _ = cookie.check();
        }
    }

    /// Reconcile `mi`'s tiling tree with the current client list. A leaf can go
    /// missing when a drop lands where no tile contains the pointer, or when a
    /// window is moved between tags; once a visible client has no leaf it is
    /// skipped by `layout_mon()`, so it stops resizing, loses its resize zones
    /// and new windows appear to tile on top of it at full size. Hidden clients
    /// keep their leaves so their place in the layout survives a tag switch.
    fn sync_tree(&mut self, mi: usize) {
        let mut leaves = Vec::new();
        if let Some(t) = &self.monitors[mi].tree {
            t.leaves(&mut leaves);
        }
        // The leaf set already collected above doubles as the membership test,
        // so appending a visible client costs a hash probe instead of walking
        // the tree again.
        let mut present: HashSet<Window> = leaves.iter().copied().collect();
        for win in leaves {
            if !self.is_managed(win) {
                let tree = &mut self.monitors[mi].tree;
                *tree = tree.take().and_then(|t| t.remove(win));
                present.remove(&win);
            }
        }

        let visible_count = self.tiled_order_count(mi);
        let area = self.tile_area_for(mi, visible_count);
        for c in &self.clients {
            if c.mon == mi && !c.floating && !c.dragging && self.is_visible(c) {
                let win = c.win;
                if present.insert(win) {
                    let tree = &mut self.monitors[mi].tree;
                    *tree = Some(tree::append(tree.take(), win, area));
                }
            }
        }
    }

    fn arrange(&mut self) -> Result {
        self.dock_dirty = true;
        self.cancel_swipe_for_layout()?;
        for mi in 0..self.monitors.len() {
            self.ensure_sel(mi);
            self.update_bar_pos(mi);
            self.sync_tree(mi);
        }
        self.apply_layout()?;
        // Minimal restack for above/below (avoid conflict: above wins)
        for c in self.clients.iter().rev() {
            if c.below && !c.above && self.is_visible(c) {
                let _ = self.conn.configure_window(
                    c.win,
                    &ConfigureWindowAux::new().stack_mode(StackMode::BELOW),
                );
            }
        }
        for c in &self.clients {
            if c.above && self.is_visible(c) {
                let _ = self.conn.configure_window(
                    c.win,
                    &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                );
            }
        }
        // `_NET_WM_STATE_ABOVE` clients were just raised; keep the bar layer
        // above them in the same pass.
        self.raise_bars()?;
        self.focus()?;
        let _ = self.update_client_list();
        let _ = self.update_client_list_stacking();
        let _ = self.update_workarea();
        #[cfg(debug_assertions)]
        self.assert_client_index();
        Ok(())
    }

    fn manage(&mut self, win: Window) -> Result {
        self.manage_on(win, None, None)
    }

    /// Adopt `win`. `initial_tags`/`initial_mon` are only passed by the startup
    /// scan: a window hidden on another workspace or monitor must not inherit
    /// the monitor/workspace that happens to be selected when rwm starts.
    fn manage_on(
        &mut self,
        win: Window,
        initial_tags: Option<u32>,
        initial_mon: Option<usize>,
    ) -> Result {
        let attrs = self
            .conn
            .get_window_attributes(win)
            .ok()
            .and_then(|c| c.reply().ok());
        if attrs
            .as_ref()
            .is_some_and(|a| a.override_redirect || a.class == WindowClass::INPUT_ONLY)
        {
            return Ok(());
        }
        if self.should_ignore_window(win) {
            return Ok(());
        }
        // A MapRequest arrives before the server maps the window (the WM has
        // SubstructureRedirect), so its attributes still say UNMAPPED there.
        // arrange() maps it right after adoption and updates the tracking.
        let initial_mapped = attrs
            .as_ref()
            .map(|a| a.map_state == x11rb::protocol::xproto::MapState::VIEWABLE)
            .unwrap_or(true);
        let pointer = self.conn.query_pointer(self.root)?.reply()?;
        let (mx, my) = (pointer.root_x as i32, pointer.root_y as i32);

        let hints = self.read_size_hints(win).unwrap_or_default();
        let transient_for = self.read_transient_for(win);
        let win_type = self.read_win_type(win);
        let pid = self.read_net_wm_pid(win);
        // Dialogs and popups belong on the monitor showing their parent. A
        // notification window without `WM_TRANSIENT_FOR` is instead matched to
        // the monitor of its application by `_NET_WM_PID`, so a popup for a
        // window on monitor 1 does not appear on monitor 2 just because the
        // pointer happens to be there. The pointer remains the fallback.
        let mi = initial_mon
            .filter(|&m| m < self.monitors.len())
            .or_else(|| self.transient_monitor(transient_for))
            .or_else(|| {
                (win_type == WinType::Notification)
                    .then(|| pid.and_then(|pid| self.pid_monitor(pid)))
                    .flatten()
            })
            .unwrap_or_else(|| {
                if win_type == WinType::Notification {
                    self.selmon
                } else {
                    self.monitor_at(mx, my)
                }
            });
        eprintln!(
            "DEBUG manage win={win:#x} type={win_type:?} pid={pid:?} transient={transient_for:?} pointer_mon={} chosen_mon={mi} pid_mon={:?}",
            self.monitor_at(mx, my),
            pid.and_then(|p| self.pid_monitor(p)),
        );

        let is_modal = self.read_net_wm_state_modal(win);
        let initial_fullscreen = self
            .read_net_wm_state(win)
            .contains(&self.atoms.net_wm_state_fullscreen);
        let take_focus = self.supports_take_focus(win);
        let (wants_input, urgent) = self.read_wm_hints(win);

        // EWMH dialog-like types, transients and modal windows float; so do
        // windows whose size hints allow exactly one size, like updater popups
        // that forget to set an EWMH window type. A window that requests a
        // fullscreen-sized window without the fullscreen state is tiled instead
        // so it does not cover the whole monitor.
        let work = self.work(mi);
        let fullscreen_sized =
            requests_fullscreen_size(&hints, work.w as i32, work.h as i32) && !initial_fullscreen;
        let should_float =
            wants_floating(win_type, transient_for, is_modal, &hints) && !fullscreen_sized;

        // Dock/Desktop: for now, do not tile normally in a heavy way; float them out of the way
        let is_dock_or_desktop = matches!(win_type, WinType::Dock | WinType::Desktop);

        // PiP-as-wallpaper: detect Picture-in-Picture windows and treat them as live wallpaper
        // These have WM_WINDOW_ROLE="PictureInPicture" and _NET_WM_WINDOW_TYPE_UTILITY
        let is_pip_wallpaper = self.is_pip_window(win, win_type);

        if !should_float && !is_dock_or_desktop {
            let work = self.tile_area(mi);
            let restore = initial_mon.is_some();
            let target = if restore {
                None
            } else {
                let leaves = self.layout_mon(mi);
                leaves
                    .iter()
                    .copied()
                    .find(|(_, r)| r.contains(mx, my))
                    .or(leaves.last().copied())
            };
            let tree = &mut self.monitors[mi].tree;
            match target {
                Some((target, rect)) => {
                    let (new_first, side_by_side) = tree::split_for_drop(rect, (mx, my));
                    if let Some(t) = tree.as_mut() {
                        t.insert(target, win, new_first, side_by_side);
                    }
                }
                None => {
                    let t = tree::append(tree.take(), win, work);
                    *tree = Some(t);
                }
            }
        }

        let tags = initial_tags.unwrap_or_else(|| self.tags_of(mi));
        let mut geom = Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        // PiP-as-wallpaper: scale to monitor size, act like a live wallpaper
        if is_pip_wallpaper {
            let mrect = self.monitors[mi].rect;
            geom = Rect {
                x: mrect.x,
                y: mrect.y,
                w: mrect.w,
                h: mrect.h,
            };
        } else if should_float || is_dock_or_desktop {
            // Dialogs and other requested-floating windows get their size from
            // WM_NORMAL_HINTS when available, then center below the bar or on
            // the transient parent. An explicit hint position wins over both.
            let parent = self.transient_geometry(transient_for, mi);
            geom = floating_geometry(&hints, self.work(mi), parent, BORDERPX);
            // Popup menus are positioned by the app (near the cursor or parent).
            // Bypass the work-area position filter and clamp so a context menu
            // can appear at the exact coordinates the app requested.
            if win_type == WinType::PopupMenu {
                if let Some((hx, hy)) = hints.requested_pos {
                    let (ox, oy) = gravity_offset(hints.gravity, geom.w as i32, geom.h as i32);
                    geom.x = hx - ox;
                    geom.y = hy - oy;
                }
            }
        }

        let stack_seq = self.next_stack_seq();
        let mut edge_wins = [NONE; 8];
        for (i, slot) in edge_wins.iter_mut().enumerate() {
            let zone = self.conn.generate_id()?;
            self.conn.create_window(
                0,
                zone,
                self.root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                x11rb::COPY_FROM_PARENT,
                &CreateWindowAux::new()
                    .override_redirect(1)
                    .event_mask(EventMask::BUTTON_PRESS)
                    .cursor(self.resize_cursor(Some(tree::ZONE_EDGES[i]))),
            )?;
            *slot = zone;
        }
        self.clients.insert(
            0,
            Client {
                win,
                tags,
                mon: mi,
                pid,
                floating: should_float || is_dock_or_desktop || is_pip_wallpaper,
                float_override: None,
                stack_seq,
                dragging: false,
                geom,
                auto_place: win_type != WinType::PopupMenu && !is_pip_wallpaper,
                hints,
                edge_wins,
                transient_for,
                win_type,
                pip_wallpaper: is_pip_wallpaper,
                is_modal,
                fullscreen: false,
                maximized_horz: false,
                maximized_vert: false,
                above: false,
                below: is_pip_wallpaper,
                demands_attention: false,
                hidden: false,
                fs_hidden: false,
                sticky: is_pip_wallpaper,
                skip_taskbar: is_pip_wallpaper,
                skip_pager: is_pip_wallpaper,
                saved_geom: None,
                saved_floating: false,
                take_focus,
                wants_input,
                wm_class: self.read_wm_class(win),
                strut: self.read_strut(win),
                urgent,
            },
        );
        self.rebuild_client_index();
        self.track_client(win, initial_mapped);
        // Don't let a tiled window spawned behind a fullscreen stack steal
        // selection/focus. It will be unmapped by arrange(); keeping the
        // fullscreen (or current) selection means actions like Super+F target
        // the visible window, not the hidden one.
        // PiP-as-wallpaper windows stay visible even under fullscreen.
        let hidden_by_fullscreen = self.monitor_fullscreen(mi)
            && !(should_float || is_dock_or_desktop || is_pip_wallpaper)
            && !initial_fullscreen;
        if !hidden_by_fullscreen && !is_pip_wallpaper {
            self.selmon = mi;
            self.monitors[mi].sel = Some(win);
        }
        // Every managed client gets both state properties. A client adopted
        // while unmapped is iconic from the start, not just one hidden later.
        let _ = self.sync_map_state(win);
        let _ = self.set_client_desktop(win, tags);
        let _ = self.set_rwm_monitor(win, mi);
        if urgent {
            if let Some(c) = self
                .client_index_of(win)
                .and_then(|idx| self.clients.get(idx))
            {
                let _ = self.sync_client_wm_state(c);
            }
        }
        // Focus-follows-mouse needs EnterNotify even on fullscreen monitors so
        // monitor crossings restore focus when the pointer returns.
        let mask = EventMask::ENTER_WINDOW | EventMask::PROPERTY_CHANGE | EventMask::FOCUS_CHANGE;
        self.conn
            .change_window_attributes(win, &ChangeWindowAttributesAux::new().event_mask(mask))?;
        self.grab_buttons(win)?;
        self.grab_pip_escape(win)?;
        // Some clients set _NET_WM_STATE_FULLSCREEN on the window before
        // mapping instead of sending a _NET_WM_STATE message. Honor that
        // initial state so they do not need a manual keybind toggle.
        if initial_fullscreen
            && !self
                .client_index_of(win)
                .is_some_and(|idx| self.clients[idx].fullscreen)
        {
            self.toggle_fullscreen_for(win)?;
        } else {
            self.arrange()?;
        }
        let mon = self
            .client_index_of(win)
            .map(|idx| self.clients[idx].mon)
            .unwrap_or(self.selmon);
        self.dock_reveal(mon);
        // A fast return can request the close before Zen has mapped the PiP
        // window. The map event is the synchronization point: close it now if
        // the browser that owns it is the one on screen.
        if is_pip_wallpaper && self.pip_close_on_map.remove(&mon) {
            let target = self.pip_browser_target(mon);
            if self.pip_target_visible(mon, target) {
                yt_log!("[rwm][yt] in-flight PiP mapped; sending deferred close monitor={mon}");
                self.send_browser_pip_toggle(mon, None, false, target)?;
            }
        }
        Ok(())
    }

    fn unmanage(&mut self, win: Window) -> Result {
        let Some(idx) = self.client_index_of(win) else {
            return Ok(());
        };
        let client = self.clients.remove(idx);
        self.rebuild_client_index();
        if self.focus_border == Some(win) {
            // No need to repaint a border on a window that is going away.
            self.focus_border = None;
        }
        self.iconified_stack.retain(|&w| w != win);
        self.client_maps.borrow_mut().remove(&win);
        self.name_cache.borrow_mut().remove(&win);
        self.icon_cache.borrow_mut().remove(&win);
        self.dock_icon_cache.borrow_mut().remove(&win);
        self.geom_cache.borrow_mut().remove(&win);
        for zone in client.edge_wins {
            self.conn.destroy_window(zone)?;
            self.geom_cache.borrow_mut().remove(&zone);
            self.mapped_zones.borrow_mut().remove(&zone);
        }
        let mi = client.mon;
        if client.pip_wallpaper {
            // The PiP window is gone; the next return has nothing to close.
            self.pip_open_requested.remove(&mi);
            self.pip_close_on_map.remove(&mi);
            self.pip_owner.remove(&mi);
        }
        let m = &mut self.monitors[mi];
        m.tree = m.tree.take().and_then(|t| t.remove(win));
        if m.sel == Some(win) {
            m.sel = None;
        }
        self.arrange()?;
        self.dock_reveal(mi);
        Ok(())
    }

    fn client_name(&self, win: Window) -> String {
        if let Some(name) = self.name_cache.borrow().get(&win) {
            return name.clone();
        }
        let utf8 = self
            .conn
            .get_property(
                false,
                win,
                self.atoms.net_wm_name,
                self.atoms.utf8_string,
                0,
                256,
            )
            .ok()
            .and_then(|c| c.reply().ok());
        let name = if let Some(r) = utf8.filter(|r| !r.value.is_empty()) {
            String::from_utf8_lossy(&r.value).into_owned()
        } else {
            self.conn
                .get_property(false, win, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 256)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| String::from_utf8_lossy(&r.value).into_owned())
                .unwrap_or_default()
        };
        self.name_cache.borrow_mut().insert(win, name.clone());
        name
    }

    /// AnDWM's `updateicon()` + `geticonprop()` for the bar: decode the
    /// selected client's `_NET_WM_ICON` once and reuse it until that property
    /// changes. A missing icon is cached as `None` so idle frames do not keep
    /// asking clients for a property they never set.
    fn client_icon(&self, win: Window) -> Option<crate::icon::ClientIcon> {
        if let Some(cached) = self.icon_cache.borrow().get(&win) {
            return cached.clone();
        }
        let icon = self.read_client_icon(win);
        self.icon_cache.borrow_mut().insert(win, icon.clone());
        icon
    }

    fn read_client_icon(&self, win: Window) -> Option<crate::icon::ClientIcon> {
        self.read_client_icon_sized(win, CLIENT_ICON_SIZE)
    }

    fn read_client_icon_sized(&self, win: Window, target: u32) -> Option<crate::icon::ClientIcon> {
        let prop = self
            .conn
            .get_property(
                false,
                win,
                self.atoms.net_wm_icon,
                AtomEnum::ANY,
                0,
                u32::MAX,
            )
            .ok()?
            .reply()
            .ok()?;
        if prop.format != 32 || prop.value.len() < 12 {
            return None;
        }
        // 32-bit X11 properties are arrays of native-endian cardinals.
        let data: Vec<u32> = prop
            .value
            .chunks_exact(4)
            .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let id = self.icon_seq.get() + 1;
        let icon = crate::icon::client_icon(&data, target, id)?;
        self.icon_seq.set(id);
        Some(icon)
    }

    /// Redraws every shown bar. Returns true when the clock text changed.
    pub fn update_clock(&mut self) -> bool {
        let now = now_clock();
        if now == self.clock {
            return false;
        }
        let previous = std::mem::replace(&mut self.clock, now);
        // Start the per-character roll from the time that was actually on
        // screen. The GL path animates only digits that differ; the XRender
        // fallback still swaps the whole string in one frame.
        self.clock_text_roll = self.clock_gl.as_ref().map(|_| ClockTextRoll {
            from: previous,
            started: Instant::now(),
        });
        true
    }

    /// Advance the clock text roll. Returns true while a frame must be drawn,
    /// including the final frame that replaces the animation with static text.
    fn update_clock_text_roll(&mut self) -> bool {
        let Some(roll) = self.clock_text_roll.as_ref() else {
            return false;
        };
        if roll.done(Instant::now()) {
            self.clock_text_roll = None;
        }
        true
    }

    fn clock_text_roll_active(&self) -> bool {
        self.clock_gl.is_some()
            && self
                .clock_text_roll
                .as_ref()
                .is_some_and(|roll| !roll.done(Instant::now()))
    }

    /// Maps one side's normalized level to its dBFS meter. `CLOCK_METER_MIN_DB`
    /// is 0 px and full scale is `CLOCK_ANIM_EXTRA` px for that side.
    fn clock_extra_from_rms(normalized_rms: f32) -> i32 {
        let db = if normalized_rms > 1e-8 {
            20.0 * normalized_rms.log10()
        } else {
            -100.0
        };
        // Expand around the expected normalized peak so quiet passages drop
        // much lower and beats push higher, instead of hovering at one level.
        let center = 20.0 * (config::CLOCK_RMS_TARGET * config::CLOCK_EXPECTED_CREST).log10();
        let db = (center + (db - center) * config::CLOCK_DYNAMIC_EXPAND)
            .clamp(config::CLOCK_METER_MIN_DB, 0.0);
        let span = -config::CLOCK_METER_MIN_DB;
        let px = (db - config::CLOCK_METER_MIN_DB) / span * config::CLOCK_ANIM_EXTRA as f32;
        let step = config::CLOCK_ANIM_STEP.max(1);
        let raw = px as i32;
        ((raw / step) * step).clamp(0, config::CLOCK_ANIM_EXTRA)
    }

    /// Adapts a linear gain so `rms` lands near `CLOCK_RMS_TARGET`. Near silence
    /// the previous gain is held, and changes are smoothed in log (dB) space
    /// with the same time constant in both directions.
    fn adaptive_gain(gain: f32, rms: f32, dt: f32) -> f32 {
        let desired = if rms >= config::CLOCK_RMS_GATE {
            (config::CLOCK_RMS_TARGET / rms.max(config::CLOCK_RMS_FLOOR))
                .clamp(config::CLOCK_GAIN_MIN, config::CLOCK_GAIN_MAX)
        } else {
            gain
        };
        let alpha = 1.0 - (-dt / config::CLOCK_GAIN_ADAPT_SECS).exp();
        let current = gain.max(1e-6).ln();
        let target = desired.max(1e-6).ln();
        (current + (target - current) * alpha).exp()
    }

    /// Samples the PipeWire levels on the shared `BAR_TICK` grid. Each side's
    /// RMS drives its own adaptive gain (the same normalization algorithm);
    /// the normalized peak goes straight to that side of the meter. Returns
    /// true when either quantized width changed.
    pub fn update_clock_anim(&mut self) -> bool {
        let Some(level) = self.clock_level.as_ref() else {
            return false;
        };
        let now = Instant::now();
        let elapsed = now.duration_since(self.clock_anim_last);
        if elapsed + TICK_GRACE < BAR_TICK {
            return false;
        }
        self.clock_anim_last = now;

        // Cap long gaps (e.g. while a popup owns the center window) so the
        // gain does not jump in one step when animation resumes.
        let dt = elapsed.as_secs_f32().min(0.1);
        let (left, right) = crate::sound::read(level);
        self.clock_gain_left = Self::adaptive_gain(self.clock_gain_left, left.rms, dt);
        self.clock_gain_right = Self::adaptive_gain(self.clock_gain_right, right.rms, dt);
        let extra_left = Self::clock_extra_from_rms(left.peak * self.clock_gain_left);
        let extra_right = Self::clock_extra_from_rms(right.peak * self.clock_gain_right);
        if extra_left == self.clock_extra_left && extra_right == self.clock_extra_right {
            return false;
        }
        self.clock_extra_left = extra_left;
        self.clock_extra_right = extra_right;
        true
    }

    /// Redraws every shown bar. Returns true when the status text changed.
    pub fn update_status(&mut self) -> bool {
        let new_status = self.status.sample_with_mpris(Some(&self.mpris));
        // Compare the typed values directly; both `key()` calls used to
        // allocate two strings on every 1 s tick.
        if new_status != self.bar_status {
            self.bar_status = new_status;
            true
        } else {
            false
        }
    }

    pub fn update_mpris(&mut self) -> bool {
        let mut latest = None;
        while let Ok(snapshot) = self.mpris_rx.try_recv() {
            latest = Some(snapshot);
        }
        let mut yt_latest = None;
        while let Ok(state) = self.yt_rx.try_recv() {
            yt_latest = Some(state);
        }
        let yt_changed = yt_latest.is_some();
        if let Some(state) = yt_latest {
            let significant = state.present != self.yt.present
                || state.active != self.yt.active
                || state.playing != self.yt.playing
                || state.url != self.yt.url;
            if significant {
                yt_log!(
                    "[rwm][yt] bridge state present={} active={} playing={} url={}",
                    state.present, state.active, state.playing, state.url
                );
            }
            if state.present {
                self.yt_last_seen = Some(Instant::now());
            } else {
                self.yt_last_seen = None;
            }
            self.yt = state;
        }
        // If the bridge stops reporting, fall back to native MPRIS automatically.
        if self.yt.present {
            let stale = self
                .yt_last_seen
                .is_some_and(|t| t.elapsed() > Duration::from_secs(5));
            if stale {
                self.yt = crate::rwm_bridge::YoutubeState::default();
                self.yt_last_seen = None;
            }
        }

        if latest.is_none() && !yt_changed {
            // Still refresh periodically while yt is active so progress advances smoothly.
            if !self.yt.present {
                // The bridge may have gone stale while the merged snapshot was
                // still marked playing. `latest` is None here, so no native
                // player is left to hold the dim guard.
                self.dim.set_inhibited(false);
                return false;
            }
        }

        let yt_active = self.yt.present;
        let native_for_match = latest.clone().unwrap_or_else(|| self.mpris.clone());
        let is_youtube_player = yt_active
            || crate::rwm_bridge::is_bridge_service(&native_for_match.service)
            || crate::rwm_bridge::is_bridge_service(&self.mpris.service)
            || crate::rwm_bridge::is_youtube_mpris(
                &native_for_match.service,
                &native_for_match.url,
                &native_for_match.title,
            );

        // Base snapshot:
        // - YouTube: start from current snapshot so native MPRIS can't snap
        //   position/volume back. Merge metadata only.
        // - Otherwise: use latest native MPRIS snapshot.
        let mut snapshot = if is_youtube_player {
            self.mpris.clone()
        } else {
            latest.clone().unwrap_or_else(|| self.mpris.clone())
        };

        // Merge native MPRIS metadata, but never take position/length/volume for YouTube.
        if let Some(native) = latest.clone() {
            if is_youtube_player {
                snapshot.present = native.present || yt_active || snapshot.present;
                snapshot.playing = native.playing;
                snapshot.service = native.service;
                snapshot.artist = native.artist;
                snapshot.title = native.title;
                snapshot.art_url = native.art_url;
                snapshot.artwork = native.artwork;
                snapshot.url = native.url;
                // Do NOT copy native.position/length/volume/progress.
            } else {
                // Non-YouTube: apply normal native snapshot, but keep local optimistic
                // volume while dragging to avoid slider jump-back.
                snapshot = native;
            }
        }

        if yt_active {
            if yt_changed || !crate::rwm_bridge::is_bridge_service(&self.mpris.service) {
                snapshot = crate::rwm_bridge::overlay_snapshot(snapshot, &self.yt);
            } else {
                snapshot.present = true;
                snapshot.playing = self.yt.playing;
                snapshot.volume = self.yt.volume.clamp(0.0, 1.0);
                if (snapshot.length - self.yt.duration.max(0.0)).abs() > 0.5 {
                    snapshot.length = self.yt.duration.max(0.0);
                }
                if snapshot.artist.is_empty() {
                    snapshot.artist = "YOUTUBE".to_string();
                }
            }
        } else if is_youtube_player {
            // YouTube detected (native MPRIS) but extension bridge state not present.
            // Disable MPRIS volume/position/length as requested: keep bridge values if known.
            if self.yt_last_seen.is_some() {
                snapshot.volume = self.yt.volume.clamp(0.0, 1.0);
                snapshot.length = self.yt.duration.max(0.0);
            } else {
                snapshot.volume = self.mpris.volume.clamp(0.0, 1.0);
            }
            snapshot.progress = if snapshot.length > 0.0 {
                Some(((snapshot.position / snapshot.length).clamp(0.0, 1.0)) as f32)
            } else {
                snapshot.progress
            };
        }

        // Transport controls must target a real MPRIS player service.
        // Never keep the synthetic bridge placeholder as the control target.
        if let Some(native) = latest.as_ref() {
            if !native.service.is_empty() && !crate::rwm_bridge::is_bridge_service(&native.service) {
                snapshot.service = native.service.clone();
            }
        } else if (snapshot.service.is_empty() || crate::rwm_bridge::is_bridge_service(&snapshot.service))
            && !self.mpris.service.is_empty()
            && !crate::rwm_bridge::is_bridge_service(&self.mpris.service)
        {
            snapshot.service = self.mpris.service.clone();
        }
        if crate::rwm_bridge::is_bridge_service(&snapshot.service) {
            snapshot.service.clear();
        }

        // Prevent drag "jump back" while user is actively changing volume.
        // Keep local optimistic volume until bridge/native catches up or timeout.
        if self.mpris_volume_drag {
            if let Some((pending, _)) = self.mpris_volume_pending {
                snapshot.volume = pending;
            }
        } else if let Some((pending, sent_at)) = self.mpris_volume_pending {
            let close = (snapshot.volume - pending).abs() <= 0.02;
            let timed_out = sent_at.elapsed() > Duration::from_millis(1500);
            if close || timed_out {
                self.mpris_volume_pending = None;
            } else {
                // Keep optimistic value briefly to avoid visible bounce.
                snapshot.volume = pending;
            }
        }

        let scroll_text = if snapshot.present && snapshot.playing {
            snapshot.scroll_text()
        } else {
            String::new()
        };
        if scroll_text != self.mpris_scroll_text {
            self.mpris_scroll_text = scroll_text;
            self.mpris_scroll_px = 0;
            self.mpris_scroll_next = Instant::now();
        }
        let artwork_changed = match (&self.mpris.artwork, &snapshot.artwork) {
            (None, None) => false,
            (Some(a), Some(b)) => !std::sync::Arc::ptr_eq(a, b),
            _ => true,
        };
        let changed = self.mpris.present != snapshot.present
            || self.mpris.playing != snapshot.playing
            || self.mpris.service != snapshot.service
            || self.mpris.artist != snapshot.artist
            || self.mpris.title != snapshot.title
            || self.mpris.art_url != snapshot.art_url
            || artwork_changed
            || self.mpris.progress != snapshot.progress
            || (self.mpris.volume - snapshot.volume).abs() > 0.001
            || (self.mpris.position - snapshot.position).abs() > 0.25
            || (self.mpris.length - snapshot.length).abs() > 0.25;
        self.mpris = snapshot;
        // Playback, not mere player presence: a paused video should dim like
        // any other idle desktop. The guard is a no-op until this changes.
        self.dim
            .set_inhibited(config::INHIBIT_DIM_WHILE_PLAYING && self.mpris.playing);
        if !self.mpris.present {
            self.mpris_hovered = false;
            self.mpris_marker_hovered = false;
            self.mpris_volume_drag = false;
            self.mpris_volume_pending = None;
            self.mpris_volume_last_sent_at = None;
        }
        let status_changed = self.update_status();
        changed || status_changed
    }

    pub fn update_mpris_scroll(&mut self) -> bool {
        if !self.scroll_active() {
            self.mpris_scroll_next = Instant::now();
            return false;
        }
        let now = Instant::now();
        if now < self.mpris_scroll_next {
            return false;
        }
        self.mpris_scroll_next = now + BAR_TICK * SCROLL_TICKS;
        let text_width = self.metrics.text_width(&self.mpris_scroll_text);
        let cycle = (text_width + 32).max(1) as u32;
        self.mpris_scroll_px = (self.mpris_scroll_px + 1) % cycle;
        true
    }

    /// Whether a title is currently scrolling. Both the scroll step and the
    /// main loop's next deadline use this, so they cannot disagree.
    fn scroll_active(&self) -> bool {
        if !self.mpris.present || !self.mpris.playing || self.mpris_scroll_text.is_empty() {
            return false;
        }
        self.metrics.text_width(&self.mpris_scroll_text) + 16 > 240
    }

    /// Picks the earliest deadline for the next bar tick. Keeping this pure
    /// makes the 60 fps clock guarantee testable without a live `Wm`.
    fn bar_next_tick(
        now: Instant,
        status_next: Instant,
        clock_animate: bool,
        finder_active: bool,
        clipboard_active: bool,
        notification_center_active: bool,
        osd_active: bool,
        scroll_active: bool,
        scroll_next: Instant,
        finder_next: Option<Instant>,
        clipboard_next: Option<Instant>,
        fullscreen_idle: bool,
    ) -> Instant {
        if fullscreen_idle {
            // The pointer's monitor is fullscreen and its bar is unmapped. No
            // animation, status or scrolling needs a 60 fps wakeup; only drain
            // channel-delivered notifications at a slow cadence.
            return now + FULLSCREEN_IDLE_POLL;
        }
        let mut next = status_next;
        // Clamp the poll timeout to BAR_TICK while the clock visualizer is
        // enabled. Sampling only when the last sample already differs from the
        // drawn width misses levels that arrive just after the deadline was
        // computed, which left idle animation at 1 fps. Finder, clipboard,
        // notification history, and OSD own the center window and freeze the
        // animated clock width.
        if clock_animate && !finder_active && !clipboard_active && !notification_center_active && !osd_active {
            next = next.min(now + BAR_TICK);
        }
        if scroll_active {
            next = next.min(scroll_next);
        }
        if let Some(finder_next) = finder_next {
            next = next.min(finder_next);
        }
        if let Some(clipboard_next) = clipboard_next {
            next = next.min(clipboard_next);
        }
        next.min(now + IDLE_POLL)
    }

    pub fn needs_refresh(&self) -> bool {
        self.bar_dirty || self.dock_dirty
    }

    pub fn finder_active(&self) -> bool {
        self.finder.is_active()
    }

    /// The bar is only animated on the monitor under the pointer. While that
    /// monitor shows a fullscreen window its bar is unmapped, so every per-tick
    /// bar task (PipeWire level math, status sampling, title scroll, repaints)
    /// can be skipped. Finder keeps its frames even on a fullscreen monitor.
    fn bar_suspended_now(&self) -> bool {
        !self.finder.is_active()
            && !self.clipboard.is_active()
            && self.monitor_fullscreen(self.selmon)
    }

    /// Applies the current fullscreen-idle state. Called after every event batch
    /// so pointer crossings, fullscreen toggles and tag changes take effect even
    /// when the next timed refresh was still far away. The transition itself
    /// forces one normal refresh: entering hides the bar and clears any popup,
    /// leaving restores them from current values.
    pub fn sync_bar_suspended(&mut self) {
        let suspended = self.bar_suspended_now();
        if suspended == self.bar_suspended {
            return;
        }
        self.bar_suspended = suspended;
        self.set_touchpad_suspended(suspended);
        if let Some(level) = self.clock_level.as_ref() {
            crate::sound::set_paused(level, suspended);
        }
        // Leaving fullscreen must pick up wherever the pointer is now, or the
        // highlight/focus can stay stale after a monitor crossing.
        if !suspended
            && let Some(pointer) = self
                .conn
                .query_pointer(self.root)
                .ok()
                .and_then(|c| c.reply().ok())
        {
            let _ = self.activate_monitor_at(pointer.root_x as i32, pointer.root_y as i32);
        }
        self.bar_dirty = true;
    }

    /// Deadline for the next bar tick. The main loop blocks on the X connection
    /// until this instant or an event, making this the only wakeup source.
    pub fn next_tick(&self) -> Instant {
        let now = Instant::now();
        let finder_active = self.finder.is_active();
        let finder_next = finder_active.then(|| {
            // dwm's run(): 0 ms while a frame is pending, 10 ms for ease/scroll,
            // 30 ms for the slower fades, 500 ms for the caret.
            self.finder.next_tick(now)
        });
        let clipboard_active = self.clipboard.is_active();
        // Also poll for a capture result or a pending history write while the
        // strip is closed; both complete on background threads.
        let clipboard_next = self.clipboard.next_tick(now);
        let notification_center_active = self.notification.is_center_active();
        let osd_active = self.osd_active();
        let next = Self::bar_next_tick(
            now,
            self.status.next_sample(),
            config::CLOCK_ANIMATE,
            finder_active,
            clipboard_active,
            notification_center_active,
            osd_active,
            self.scroll_active(),
            self.mpris_scroll_next,
            finder_next,
            clipboard_next,
            self.bar_suspended,
        );
        let next = if !self.bar_suspended
            && self.notification.is_active()
            && !self.notification.is_center_deferred()
        {
            next.min(self.notification.next_tick(now))
        } else {
            next
        };
        let next = if !self.bar_suspended
            && !finder_active
            && !clipboard_active
            && !notification_center_active
            && self.clock_text_roll_active()
        {
            // Text rolls are short but need the same 60 Hz grid as the audio
            // meter. Idle clocks fall back to the normal slow deadline.
            next.min(now + BAR_TICK)
        } else {
            next
        };
        let mut next = if self.window_keys.is_active() {
            next.min(self.window_keys.next)
        } else {
            next
        };
        // The dock has no slide animation; it only needs a wakeup when its
        // hide deadline comes due.
        for m in &self.monitors {
            if let Some(deadline) = m.dock.next_deadline() {
                next = next.min(deadline);
            }
        }
        if let Some(osd) = self.osd {
            next = next.min(osd.shown_at + OSD_TIMEOUT);
            if (osd.fill_value - osd.value as f32).abs() > 0.5 {
                next = next.min(osd.anim_started + OSD_FILL);
            }
        }
        next
    }

    pub fn clipboard_active(&self) -> bool {
        self.clipboard.is_active()
    }

    /// Recomputes and updates the positions and widths of all bar windows.
    pub fn update_bars_geometry(&self) -> Result {
        for mi in 0..self.monitors.len() {
            self.resize_bar_win(mi)?;
        }
        Ok(())
    }

    /// dwm's `finder_popup_*` geometry: center the popup on the clock window
    /// and let it grow downward into a tall ARGB window.
    fn finder_place(&self, mi: usize) -> Option<(i32, i32, u32, u32)> {
        let m = &self.monitors[mi];
        let (x, width) = self.clock_place(mi)?;
        let (w, h) = self.finder.popup_size(self.bar_h() as u32);
        // `barwidths()` reserved exactly `w`, and clock animation is suppressed
        // while Finder owns the center window, so its own geometry is the popup.
        debug_assert_eq!(width, w as i32);
        Some((x, m.by, w, h))
    }

    /// Center the fixed clipboard panel on the clock window, flush with the top
    /// of the bar.
    fn clipboard_place(&self, mi: usize) -> Option<(i32, i32, u32, u32)> {
        let m = &self.monitors[mi];
        let (x, width) = self.clock_place(mi)?;
        let w = config::CLIPBOARD_WIDTH;
        // `barwidths()` reserved exactly `CLIPBOARD_WIDTH` while the strip is
        // open, and clock animation is suppressed while it owns the window.
        debug_assert_eq!(width, w);
        Some((x, m.by, w as u32, config::CLIPBOARD_HEIGHT as u32))
    }

    fn clipboard_pointer_inside(&self, x: i32, y: i32) -> bool {
        self.clipboard_place(self.selmon)
            .is_some_and(|(px, py, w, h)| {
                x >= px && x < px + w as i32 && y >= py && y < py + h as i32
            })
    }

    /// Remembers which window had X input focus before the clipboard strip took
    /// over, so closing it can hand the keyboard back. Mirrors
    /// `remember_finder_focus`, using a `Window` sentinel instead of an `Option`.
    fn remember_clipboard_focus(&mut self) -> Result {
        if self.clipboard_saved_focus != NONE {
            return Ok(());
        }
        let focused = self.conn.get_input_focus()?.reply()?.focus;
        let clipboard_window = self.monitors.iter().any(|m| m.barcenterwin == focused);
        let real_window = focused != u32::from(InputFocus::NONE)
            && focused != u32::from(InputFocus::POINTER_ROOT)
            && focused != self.root
            && !clipboard_window;
        self.clipboard_saved_focus = if real_window { focused } else { NONE };
        Ok(())
    }

    /// Gives X input focus back to the window that had it before the clipboard
    /// strip. If it was destroyed while the strip was open, fall back to root.
    fn restore_clipboard_focus(&mut self) -> Result {
        let saved = self.clipboard_saved_focus;
        self.clipboard_saved_focus = NONE;
        let alive = saved != NONE
            && self
                .conn
                .get_window_attributes(saved)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some();
        let win = if alive { saved } else { self.root };
        self.set_focus_window(win, InputFocus::PARENT)?;
        self.conn.flush()?;
        Ok(())
    }

    fn clipboard_open(&mut self) -> Result {
        // An already-open strip with no grabs can only happen on restart paths;
        // install the grabs without resetting the visible state.
        if (self.clipboard.is_active() && self.clipboard_grabbed)
            || self.finder_argb_visual == 0
            || self.finder_argb_visual_ptr.is_null()
        {
            return Ok(());
        }
        // Finder keeps priority over the clipboard: never open the strip under
        // the modal launcher.
        if self.finder.is_active() {
            return Ok(());
        }
        // Key dispatch has already synchronized selmon to the pointer. Avoid a
        // second query_pointer round trip on the Super+V open path.
        let mon = &self.monitors[self.selmon];
        let fullscreen = mon.sel.is_some_and(|w| {
            self.clients
                .iter()
                .find(|c| c.win == w)
                .is_some_and(|c| {
                    !c.pip_wallpaper && c.geom.w >= mon.rect.w && c.geom.h >= mon.rect.h
                })
        });
        if fullscreen {
            return Ok(());
        }
        self.remember_clipboard_focus()?;
        self.dismiss_osd();
        self.clipboard.open();
        self.set_bar_class(self.selmon)?;
        self.stack_finder(self.selmon, true)?;
        let win = self.monitors[self.selmon].barcenterwin;
        let _ = self
            .conn
            .grab_keyboard(true, win, CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)?
            .reply();
        let status = self
            .conn
            .grab_pointer(
                true,
                self.root,
                EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                NONE,
                NONE,
                CURRENT_TIME,
            )?
            .reply()?
            .status;
        if status != GrabStatus::SUCCESS {
            let _ = self.conn.ungrab_keyboard(CURRENT_TIME);
            return self.clipboard_close();
        }
        self.clipboard_grabbed = true;
        self.set_focus_window(win, InputFocus::PARENT)?;
        self.conn.flush()?;
        self.bar_dirty = true;
        Ok(())
    }

    /// Show the hand cursor while the pointer is over a draggable clipboard
    /// card. The center window keeps its normal inherited cursor otherwise.
    fn set_clipboard_cursor(&mut self, hand: bool) -> Result {
        if self.clipboard_hand_cursor == hand {
            return Ok(());
        }
        let win = self.monitors[self.selmon].barcenterwin;
        let cursor = if hand { self.tag_cursor } else { 0 };
        self.conn
            .change_window_attributes(win, &ChangeWindowAttributesAux::new().cursor(cursor))?;
        self.clipboard_hand_cursor = hand;
        Ok(())
    }

    /// Tears down the clipboard modal. Safe to call after the strip closed
    /// itself on Escape, Return, a click or an outside click.
    fn clipboard_close(&mut self) -> Result {
        self.clipboard.close();
        self.set_clipboard_cursor(false)?;
        // Resizing the center window back to a clock or notification generates
        // an EnterNotify at the old pointer position; suppress that synthetic
        // crossing for one grace period like Finder does.
        let (rx, ry) = self.pointer_root().unwrap_or((0, 0));
        self.notification.arm_hover_grace(rx, ry);
        if self.clipboard_grabbed {
            self.clipboard_grabbed = false;
            let _ = self.conn.ungrab_keyboard(CURRENT_TIME);
            let _ = self.conn.ungrab_pointer(CURRENT_TIME);
        }
        self.restore_clipboard_focus()?;
        for mi in 0..self.monitors.len() {
            self.set_bar_class(mi)?;
            self.stack_finder(mi, false)?;
            let win = self.monitors[mi].barcenterwin;
            self.geom_cache.borrow_mut().remove(&win);
            self.clock_drawn.borrow_mut().remove(&win);
            self.force_windows.borrow_mut().insert(win);
        }
        self.bar_dirty = true;
        Ok(())
    }

    fn clipboard_toggle(&mut self) -> Result {
        if self.clipboard.is_active() {
            self.clipboard_close()
        } else {
            self.clipboard_open()
        }
    }

    fn clipboard_draw(&mut self) -> Result {
        if !self.clipboard.is_active() {
            return Ok(());
        }
        if self.finder_argb_visual == 0 || self.finder_argb_visual_ptr.is_null() {
            return self.clipboard_close();
        }
        let mi = self.selmon;
        if self.monitor_fullscreen(mi) {
            return Ok(());
        }
        let Some((_x, _y, _w, _h)) = self.clipboard_place(mi) else {
            return Ok(());
        };
        let win = self.monitors[mi].barcenterwin;
        let screen = self.drw.screen();
        let visual = self.finder_argb_visual_ptr;
        if self
            .clipboard
            .draw(&self.metrics, screen, visual, win as u64)
            .is_err()
        {
            // A failed XRender init must not kill the WM loop; drop the modal
            // state and let the next refresh draw the normal clock.
            return self.clipboard_close();
        }
        self.geom_cache.borrow_mut().remove(&win);
        self.conn.flush()?;
        Ok(())
    }

    fn pointer_root(&self) -> Result<(i32, i32)> {
        let pointer = self.conn.query_pointer(self.root)?.reply()?;
        Ok((pointer.root_x as i32, pointer.root_y as i32))
    }

    fn finder_pointer_monitor(&self) -> Result<usize> {
        let (x, y) = self.pointer_root()?;
        Ok(self.monitor_at(x, y))
    }

    /// dwm's `finder_focus_pointer()`: after an outside click, focus the client
    /// at the click position and move selection to its monitor. The button event
    /// carries root coordinates, so this does not depend on `query_pointer()`
    /// still reporting the clicked window immediately after the grab is released.
    fn finder_focus_pointer(&mut self, x: i32, y: i32) -> Result {
        let mi = self.monitor_at(x, y);
        let found = self.clients.iter().find_map(|c| {
            self.geometry(c.mon, c.win)
                .is_some_and(|r| r.contains(x, y))
                .then_some((c.win, c.mon))
        });
        if let Some((win, mon)) = found {
            self.selmon = mon;
            self.monitors[mon].sel = Some(win);
            self.focus()?;
        } else {
            self.selmon = mi;
            self.set_focus_window(self.root, InputFocus::PARENT)?;
            self.conn.flush()?;
        }
        Ok(())
    }

    fn finder_pointer_inside(&self, x: i32, y: i32) -> bool {
        self.finder_place(self.selmon)
            .is_some_and(|(px, py, w, h)| {
                x >= px && x < px + w as i32 && y >= py && y < py + h as i32
            })
    }

    fn unmap_finder_marker(&self, mi: usize) -> Result {
        let m = &self.monitors[mi];
        self.set_mapped(m.finder_markerwin, false)?;
        m.finder_marker_stacked.set(false);
        m.finder_marker_pos.set(None);
        Ok(())
    }

    /// dwm's `finder_marker()`, using the popup geometry already computed for
    /// `resizebarwin()` instead of an XTranslateCoordinates round trip.
    fn finder_marker(&self) -> Result {
        for mi in 0..self.monitors.len() {
            let offset = if self.finder.is_active() && mi == self.selmon {
                self.finder.marker_px()
            } else {
                -1
            };
            if offset < 0 || !self.monitors[mi].showbar {
                self.unmap_finder_marker(mi)?;
                continue;
            }
            let Some((x, y, w, _)) = self.finder_place(mi) else {
                self.unmap_finder_marker(mi)?;
                continue;
            };
            let m = &self.monitors[mi];
            let mx = x + (w as i32 - crate::config::FINDER_MARKER_WIDTH) / 2;
            let my = y + offset;
            if m.finder_marker_pos.get() != Some((mx, my)) {
                self.conn.configure_window(
                    m.finder_markerwin,
                    &ConfigureWindowAux::new()
                        .x(mx)
                        .y(my)
                        .width(crate::config::FINDER_MARKER_WIDTH as u32)
                        .height(38),
                )?;
                m.finder_marker_pos.set(Some((mx, my)));
            }
            self.set_mapped(m.finder_markerwin, true)?;
            if !m.finder_marker_stacked.get() {
                self.conn.configure_window(
                    m.finder_markerwin,
                    &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                )?;
                m.finder_marker_stacked.set(true);
            }
        }
        Ok(())
    }

    /// Remembers which window had X input focus before Finder took over. Any
    /// real window is worth restoring, including one that survived a WM restart
    /// and is not in `clients` yet; root, PointerRoot, None and Finder's own
    /// popup/marker keep the existing root fallback.
    fn remember_finder_focus(&mut self) -> Result {
        if self.finder_saved_focus.is_some() {
            return Ok(());
        }
        let focused = self.conn.get_input_focus()?.reply()?.focus;
        let finder_window = self
            .monitors
            .iter()
            .any(|m| m.barcenterwin == focused || m.finder_markerwin == focused);
        let real_window = focused != u32::from(InputFocus::NONE)
            && focused != u32::from(InputFocus::POINTER_ROOT)
            && focused != self.root
            && !finder_window;
        self.finder_saved_focus = real_window.then_some(focused);
        Ok(())
    }

    /// Gives X input focus back to the window that had it before Finder. If it
    /// was destroyed while Finder was open, fall back to root like the old close
    /// path did.
    fn restore_finder_focus(&mut self) -> Result {
        let saved = self.finder_saved_focus.take();
        let alive = match saved {
            Some(win) => match self.conn.get_window_attributes(win) {
                Ok(cookie) => cookie.reply().is_ok(),
                Err(_) => false,
            },
            None => false,
        };
        let win = if alive { saved.unwrap() } else { self.root };
        self.set_focus_window(win, InputFocus::PARENT)?;
        self.conn.flush()?;
        Ok(())
    }

    fn finder_open(&mut self) -> Result {
        // dwm's drawfinder_frame() simply returns without the 32-bit visual;
        // keep the ordinary clock and skip the modal path in that case. An
        // already-active Finder with no grabs is the asynchronous OCR result
        // path: install the grabs without resetting the recognized query.
        if (self.finder.is_active() && self.finder_grabbed)
            || self.finder_argb_visual == 0
            || self.finder_argb_visual_ptr.is_null()
        {
            return Ok(());
        }
        // Finder keeps priority over the clipboard: opening it drops the strip.
        if self.clipboard.is_active() {
            self.clipboard_close()?;
        }
        self.selmon = self.finder_pointer_monitor()?;
        let mon = &self.monitors[self.selmon];
        let fullscreen = mon.sel.is_some_and(|w| {
            self.clients
                .iter()
                .find(|c| c.win == w)
                .is_some_and(|c| {
                    !c.pip_wallpaper && c.geom.w >= mon.rect.w && c.geom.h >= mon.rect.h
                })
        });
        if fullscreen {
            return Ok(());
        }
        self.remember_finder_focus()?;
        self.dismiss_osd();
        self.finder.open();
        self.set_bar_class(self.selmon)?;
        self.stack_finder(self.selmon, true)?;
        let win = self.monitors[self.selmon].barcenterwin;
        let _ = self
            .conn
            .grab_keyboard(true, win, CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)?
            .reply();
        let status = self
            .conn
            .grab_pointer(
                true,
                self.root,
                EventMask::BUTTON_PRESS | EventMask::POINTER_MOTION,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                NONE,
                NONE,
                CURRENT_TIME,
            )?
            .reply()?
            .status;
        if status != GrabStatus::SUCCESS {
            let _ = self.conn.ungrab_keyboard(CURRENT_TIME);
            return self.finder_close();
        }
        self.finder_grabbed = true;
        self.set_focus_window(win, InputFocus::PARENT)?;
        self.conn.flush()?;
        self.bar_dirty = true;
        Ok(())
    }

    /// Tears down the modal state. Unlike `Finder::close()`, this is also safe
    /// to call after `Finder` closed itself on Escape, Return or an outside
    /// click, which is why there is no `is_active()` early return here.
    fn finder_close(&mut self) -> Result {
        self.finder.close();
        // Resizing the center window back from Finder to a clock/noti-
        // fication generates an EnterNotify at the old pointer position.
        // dwm suppresses that synthetic crossing for one grace period.
        let (rx, ry) = self.pointer_root().unwrap_or((0, 0));
        self.notification.arm_hover_grace(rx, ry);
        if self.finder_grabbed {
            self.finder_grabbed = false;
            let _ = self.conn.ungrab_keyboard(CURRENT_TIME);
            let _ = self.conn.ungrab_pointer(CURRENT_TIME);
        }
        self.restore_finder_focus()?;
        for mi in 0..self.monitors.len() {
            self.set_bar_class(mi)?;
            self.stack_finder(mi, false)?;
            let win = self.monitors[mi].barcenterwin;
            self.geom_cache.borrow_mut().remove(&win);
            self.clock_drawn.borrow_mut().remove(&win);
            self.force_windows.borrow_mut().insert(win);
            self.unmap_finder_marker(mi)?;
        }
        self.bar_dirty = true;
        Ok(())
    }

    fn finder_toggle(&mut self) -> Result {
        if self.finder.is_active() {
            self.finder_close()
        } else {
            self.finder_open()
        }
    }

    fn finder_draw(&mut self) -> Result {
        if !self.finder.is_active() {
            for mi in 0..self.monitors.len() {
                self.unmap_finder_marker(mi)?;
            }
            return Ok(());
        }
        if self.finder_argb_visual == 0 || self.finder_argb_visual_ptr.is_null() {
            return self.finder_close();
        }
        let mi = self.selmon;
        let Some((x, y, _w, _h)) = self.finder_place(mi) else {
            return Ok(());
        };
        let win = self.monitors[mi].barcenterwin;
        let screen = self.drw.screen();
        let visual = self.finder_argb_visual_ptr;
        let bh = self.bar_h();
        let clock = self.clock.clone();
        let (fw, fh) = self.finder.popup_size(bh as u32);
        // MPRIS scrolling can repaint the bars dozens of times a second without
        // changing the popup. Skipping here keeps those refreshes from touching
        // the cached GL frame or even copying its XRender pixmap.
        if !self.finder.needs_draw(fw, fh, x, y, bh, &clock) {
            return Ok(());
        }
        if self
            .finder
            .draw(&mut self.drw, screen, visual, win as u64, x, y, bh, &clock)
            .is_err()
        {
            // A failed GL/presentation init must not kill the WM loop. Drop the
            // modal state and let the next refresh draw the normal clock.
            return self.finder_close();
        }
        self.geom_cache.borrow_mut().remove(&win);
        self.conn.flush()?;
        self.finder_marker()?;
        Ok(())
    }

    /// Draws the notification popup or hover history into the center ARGB
    /// window. The frame cache is shared with Finder's presentation path, so a
    /// repaint of the clock or status bar does not swap pixels needlessly.
    fn notification_draw(&mut self) -> Result {
        let force = self.notification_force.take();
        if !self.notification.is_center_active()
            || self.finder.is_active()
            || self.clipboard.is_active()
        {
            return Ok(());
        }
        if force {
            self.notification.invalidate_frame();
        }
        if self.finder_argb_visual == 0 || self.finder_argb_visual_ptr.is_null() {
            return Ok(());
        }
        let mi = self.selmon;
        if self.monitor_fullscreen(mi) {
            return Ok(());
        }
        let Some((x, _width)) = self.clock_place(mi) else {
            return Ok(());
        };
        let win = self.monitors[mi].barcenterwin;
        let y = self.monitors[mi].by;
        let bh = self.bar_h();
        let (w, h) = self.notification.popup_size(bh);
        if !self.notification.needs_draw(w, h, x, y, bh) {
            return Ok(());
        }
        let screen = self.drw.screen();
        let visual = self.finder_argb_visual_ptr;
        if self
            .notification
            .draw(&mut self.drw, screen, visual, win as u64, x, y, bh)
            .is_err()
        {
            // A failed GL init must not kill the WM loop. Archive the queue and
            // let the next refresh restore the normal clock.
            self.notification.clear_for_fullscreen(bh);
            self.bar_dirty = true;
            return Ok(());
        }
        self.geom_cache.borrow_mut().remove(&win);
        self.conn.flush()?;
        Ok(())
    }

    /// Configures and draws the two center windows synchronously, like C dwm's
    /// `drawclockbar()` followed by `drw_map()`. The center window holds only
    /// the growing visualizer; the fixed clock text lives in its own
    /// `dwm-clock-ex` window on top of it. A window whose position, size, text
    /// and focus did not change is not touched at all, so PipeWire noise cannot
    /// keep the compositor busy.
    fn draw_clock(&mut self, mi: usize) -> Result {
        // Finder, the clipboard and a live notification own the shared center
        // window before the OSD does; the OSD is dismissed when those open.
        if mi == self.selmon
            && (self.finder.is_active()
                || self.clipboard.is_active()
                || self.notification.is_center_active())
        {
            return self.draw_clock_text(mi);
        }
        if mi == self.selmon && self.osd_active() {
            return self.draw_osd(mi);
        }

        // Visualizer chrome is drawn by draw_bars() using cmds.clock.
        // This function only draws overlays on top of it.

        self.draw_clock_text(mi)
    }

    /// Draws a volume/brightness OSD in the center bar window.
    fn draw_osd(&mut self, mi: usize) -> Result {
        let Some(osd) = self.osd else { return Ok(()); };
        let m = &self.monitors[mi];
        let bh = self.bar_h();
        let (ow, oh) = self.osd_size(bh);
        let Some((cx, _cw)) = self.clock_place(mi) else { return Ok(()); };
        let base_w = self.metrics.text_width(&self.clock) + 2 * CLOCKPAD;
        let ox = cx + (base_w - ow) / 2;
        let vizwin = m.barcenterwin;
        let y = m.by;
        let key = ClockDrawn {
            x: ox,
            y,
            w: ow,
            text: format!(
                "osd:{:?}:{}:{}:{}:{}",
                osd.kind,
                osd.value,
                osd.muted,
                ow,
                osd.fill_value.round() as i32
            ),
            edge_left: true,
            edge_right: true,
            roll: None,
        };
        let forced = self.force_windows.borrow().contains(&vizwin);
        if forced || self.clock_drawn.borrow().get(&vizwin) != Some(&key) {
            let (dw, dh) = (ow.max(1) as u32, oh.max(1) as u32);
            self.place_cached(vizwin, ox, y, ow, oh)?;
            self.conn.flush()?;
            self.drw.resize(dw, dh);
            let is_brightness = matches!(osd.kind, OsdKind::Brightness);
            // Build OSD commands via the shared command pipeline, then execute.
            let osd_cmds = crate::ui::bar::osd_commands(
                &self.metrics,
                dw as i32,
                dh as i32,
                is_brightness,
                osd.value,
                osd.fill_value,
                osd.muted,
            );
            // Icon image needs to be rendered first by the caller. For now
            // the adapter draws the pill+track+text; the icon is handled
            // separately by the legacy path when ARGB is required.
            if let Err(e) = self.drw.execute_commands(&self.metrics, &osd_cmds) {
                eprintln!("rwm: osd commands: {e}");
            }
            if self.finder_argb_visual != 0 && !self.finder_argb_visual_ptr.is_null() {
                self.drw.present_picture(
                    self.drw.picture(),
                    vizwin as x11::xlib::Window,
                    self.finder_argb_visual_ptr,
                    dw,
                    dh,
                );
            } else {
                self.drw.map(vizwin as x11::xlib::Window, dw, dh);
            }
            self.clock_drawn.borrow_mut().insert(vizwin, key);
        }
        Ok(())
    }

    /// Draws the fixed text clock window over monitor `mi`'s center. Finder and
    /// the clipboard reuse it for their idle prompt, so it never touches the
    /// visualizer window that is the popup itself.
    fn draw_clock_text(&mut self, mi: usize) -> Result {
        if !self.clock_text_over_center(mi) {
            return Ok(());
        }
        let Some((tx, tw)) = self.clock_text_place(mi) else {
            return Ok(());
        };
        let m = &self.monitors[mi];
        let (clockwin, y) = (m.barclockwin, m.by);
        let focused = mi == self.selmon;
        let bh = self.bar_h();
        let extra_left = self.clock_left_extra(mi);
        let extra_right = self.clock_right_extra(mi);

        // The text is fixed at the clock base, independent of the visualizer
        // width, and is drawn in a separate input-transparent window. With an
        // ARGB visual the window itself stays fully transparent, so the
        // visualizer behind supplies the background and border.
        let clock_overlay = self.clock_drw.is_some()
            && self.finder_argb_visual != 0
            && !self.finder_argb_visual_ptr.is_null();
        let now = Instant::now();
        let (roll_progress, roll_frame, roll_from) = match self.clock_text_roll.as_ref() {
            Some(roll) if !roll.done(now) => (
                Some(roll.progress(now)),
                Some(roll.frame(now)),
                Some(roll.from.clone()),
            ),
            _ => (None, None, None),
        };
        let clock_key = ClockDrawn {
            x: tx,
            y,
            w: tw,
            text: self.clock.clone(),
            edge_left: clock_overlay || extra_left == 0,
            edge_right: clock_overlay || extra_right == 0,
            roll: roll_frame,
        };
        let clock_forced = self.force_windows.borrow().contains(&clockwin);
        if clock_forced || self.clock_drawn.borrow().get(&clockwin) != Some(&clock_key) {
            let (dw, dh) = (tw.max(1) as u32, bh.max(1) as u32);
            self.place_cached(clockwin, tx, y, tw, bh)?;
            self.conn.flush()?;
            if clock_overlay {
                let metrics = &self.metrics;
                let visual = self.finder_argb_visual_ptr;
                if let Some(gl) = self.clock_gl.as_mut() {
                    let old = roll_from.as_deref().unwrap_or(&clock_key.text);
                    let drw = self.clock_drw.as_ref().expect("clock overlay context");
                    gl.draw(
                        drw,
                        clockwin as x11::xlib::Window,
                        visual,
                        dw,
                        dh,
                        metrics,
                        old,
                        &clock_key.text,
                        roll_progress,
                        focused,
                    )?;
                } else {
                    let drw = self.clock_drw.as_mut().expect("clock overlay context");
                    drw.resize(dw, dh);
                    let overlay_cmds = crate::ui::bar::clock_text_overlay_commands(
                        &self.metrics,
                        dw as i32,
                        bh,
                        &clock_key.text,
                    );
                    if let Err(e) = drw.execute_commands_inner(Some(&self.metrics), &overlay_cmds) {
                        eprintln!("rwm: clock overlay commands: {e}");
                    }
                    drw.present_picture(drw.picture(), clockwin as x11::xlib::Window, visual, dw, dh);
                }
            } else {
                self.drw.resize(dw, dh);
                let text_cmds = clock_text_commands(
                    &self.metrics,
                    dw as i32,
                    bh,
                    &clock_key.text,
                    clock_key.edge_left,
                    clock_key.edge_right,
                );
                if let Err(e) = self.drw.execute_commands(&self.metrics, &text_cmds) {
                    eprintln!("rwm: clock text commands: {e}");
                }
                self.drw.map(clockwin as x11::xlib::Window, dw, dh);
            }
            self.clock_drawn.borrow_mut().insert(clockwin, clock_key);
        }
        Ok(())
    }

    /// Whether the dock may appear on `mi`. A pointer grab hides it unless the
    /// workspace is empty or the bottom band is free; a fullscreen client covers
    /// the whole monitor, so the dock stays hidden. Finder and the clipboard
    /// strip are top-center overlays that never cover the dock, so opening them
    /// must not close it.
    ///
    /// A dock pinned open by an empty workspace stays visible during a pointer
    /// grab: dragging a window on one monitor must not hide another monitor's
    /// only launcher. The same holds while moving a floating window that still
    /// leaves the bottom band free: the dock only hides once the window
    /// actually covers the space it needs.
    fn dock_active_for(&self, mi: usize, empty_workspace: bool, bottom_free: bool) -> bool {
        (empty_workspace || bottom_free || !self.pointer_grabbed) && !self.monitor_fullscreen(mi)
    }

    /// Whether the monitor's current workspace has any taskbar-eligible window.
    /// A hidden (iconified) client still counts as open, because it belongs to
    /// this workspace and can be restored from the dock. Only helper windows
    /// (desktop, notifications, splash, popups) are ignored.
    fn dock_workspace_has_windows(&self, mi: usize) -> bool {
        let tags = self.tags_of(mi);
        self.clients.iter().any(|c| {
            c.mon == mi
                && c.tags & tags != 0
                && !c.skip_taskbar
                && !is_popup_win_type(c.win_type)
                && !matches!(
                    c.win_type,
                    WinType::Desktop
                        | WinType::Dock
                        | WinType::Notification
                        | WinType::Splash
                        | WinType::Combo
                        | WinType::Dnd
                )
        })
    }

    /// True when no visible window covers the dock's bottom band on this
    /// monitor, so the dock can show without sitting on top of a window.
    fn dock_bottom_free(&self, mi: usize) -> bool {
        let m = &self.monitors[mi];
        let r = m.rect;
        let band_h =
            (config::DOCK_ICON_SIZE + 2 * config::DOCK_PADDING + config::DOCK_BOTTOM_MARGIN).max(1);
        let band_top = r.y + r.h as i32 - band_h;
        let band_bottom = r.y + r.h as i32;
        let band_left = r.x;
        let band_right = r.x + r.w as i32;
        !self.clients.iter().any(|c| {
            if c.mon != mi || c.hidden || c.fs_hidden || c.tags & self.tags_of(mi) == 0 {
                return false;
            }
            if c.skip_taskbar
                || is_popup_win_type(c.win_type)
                || matches!(
                    c.win_type,
                    WinType::Desktop
                        | WinType::Dock
                        | WinType::Notification
                        | WinType::Splash
                        | WinType::Combo
                        | WinType::Dnd
                )
            {
                return false;
            }
            let g = c.geom;
            let top = g.y;
            let bottom = g.y + g.h as i32;
            let left = g.x;
            let right = g.x + g.w as i32;
            // Intersects the bottom band?
            top < band_bottom && bottom > band_top && left < band_right && right > band_left
        })
    }

    /// Briefly reveal the dock on a monitor (used after window/workspace actions).
    fn dock_reveal(&mut self, mi: usize) {
        if mi >= self.monitors.len() {
            return;
        }
        let now = Instant::now();
        let empty_workspace = !self.dock_workspace_has_windows(mi);
        let bottom_free = self.dock_bottom_free(mi);
        let active = self.dock_active_for(mi, empty_workspace, bottom_free);
        if !active {
            return;
        }
        let pane = &mut self.monitors[mi].dock;
        pane.shown = true;
        pane.hide_at = Some(now + Duration::from_millis(config::DOCK_REVEAL_MS));
        pane.dirty = true;
        self.dock_dirty = true;
    }

    fn dock_pinned_index(&self, class: Option<&(String, String)>) -> Option<usize> {
        let (instance, class) = class?;
        config::DOCK_APPS.iter().position(|app| {
            app.classes.iter().any(|alias| {
                alias.eq_ignore_ascii_case(instance) || alias.eq_ignore_ascii_case(class)
            })
        })
    }

    fn is_browser_class(class: Option<&(String, String)>) -> bool {
        let Some((instance, class)) = class else {
            return false;
        };
        let i = instance.to_ascii_lowercase();
        let c = class.to_ascii_lowercase();
        let is = |s: &str| {
            s.contains("firefox")
                || s.contains("librewolf")
                || s.contains("floorp")
                || s.contains("zen")
                || s.contains("waterfox")
                || s == "navigator"
                || s.contains("chromium")
                || s.contains("google-chrome")
                || s.contains("brave-browser")
                || s.contains("vivaldi")
                || s.contains("microsoft-edge")
                || s.contains("epiphany")
                || s.contains("qutebrowser")
        };
        is(&i) || is(&c)
    }

    fn monitor_has_visible_browser(&self, mi: usize, tags: u32) -> bool {
        self.clients.iter().any(|c| {
            c.mon == mi
                && !c.hidden
                && !c.fs_hidden
                && (c.tags & tags) != 0
                && !c.pip_wallpaper
                && Self::is_browser_class(c.wm_class.as_ref())
        })
    }

    /// True while this monitor still has an open Picture-in-Picture overlay.
    /// PiP windows are sticky, so they stay visible on every workspace; that is
    /// exactly the state we need to reconcile when the browser workspace comes
    /// back.
    fn monitor_has_pip(&self, mi: usize) -> bool {
        self.clients
            .iter()
            .any(|c| c.mon == mi && c.pip_wallpaper && !c.hidden)
    }

    /// The browser window the current YouTube state belongs to. Prefer the
    /// window that already opened this monitor's PiP, then the window whose OS
    /// title contains the selected YouTube tab title. Firefox appends its own
    /// suffix to that title, so a substring match identifies the right window
    /// even when several Zen windows share a monitor.
    fn pip_browser_target(&self, mi: usize) -> Option<Window> {
        let is_browser = |c: &Client| {
            c.mon == mi && !c.pip_wallpaper && Self::is_browser_class(c.wm_class.as_ref())
        };
        if let Some(&win) = self.pip_owner.get(&mi) {
            if self
                .client_index_of(win)
                .is_some_and(|idx| is_browser(&self.clients[idx]))
            {
                return Some(win);
            }
        }
        if !self.yt.present || !self.yt.active {
            return None;
        }
        let title = self.yt.title.trim();
        if title.is_empty() {
            return None;
        }
        self.clients
            .iter()
            .filter(|c| is_browser(c))
            .map(|c| c.win)
            .find(|&win| self.client_name(win).contains(title))
    }

    /// Whether the PiP browser is on screen with the given tag set. When no
    /// window can be identified, fall back to "any visible browser" so a PiP
    /// opened outside rwm is still reconciled.
    fn pip_target_visible_on(&self, mi: usize, target: Option<Window>, tags: u32) -> bool {
        match target {
            Some(win) => self.client_index_of(win).is_some_and(|idx| {
                let c = &self.clients[idx];
                !c.hidden && !c.fs_hidden && (c.sticky || (c.tags & tags) != 0)
            }),
            None => self.monitor_has_visible_browser(mi, tags),
        }
    }

    /// Same as [`Self::pip_target_visible_on`] for the monitor's current view.
    fn pip_target_visible(&self, mi: usize, target: Option<Window>) -> bool {
        self.pip_target_visible_on(mi, target, self.tags_of(mi))
    }

    /// Send Ctrl+Shift+] through XTest to the browser playing YouTube. The
    /// workspace edge decision remains monitor-local. If the browser is not
    /// focused yet, temporarily focus it so the shortcut is not delivered to a
    /// terminal or dock on the same workspace.
    ///
    /// `open` selects the direction: leaving a browser opens PiP, returning to
    /// it closes PiP. The last successful chord is tracked as an in-flight
    /// request because the PiP window can still be opening when a fast return
    /// arrives. Opening also waits for playback, while closing does not.
    fn send_browser_pip_toggle(
        &mut self,
        mi: usize,
        extra: Option<Window>,
        open: bool,
        target_hint: Option<Window>,
    ) -> Result {
        let pip_open = self.monitor_has_pip(mi);
        // A leave edge can send `open` before the PiP window is mapped. Treat
        // that in-flight request as open so a fast return still sends `close`.
        let expected_open = pip_open || self.pip_open_requested.contains(&mi);
        yt_log!(
            "[rwm][yt] shortcut check monitor={mi} open={open} pip_open={pip_open} \
             requested={} present={} active={} playing={} title={:?} hint={:?} url={}",
            self.pip_open_requested.contains(&mi),
            self.yt.present,
            self.yt.active,
            self.yt.playing,
            self.yt.title,
            target_hint.map(|w| format!("0x{w:x}")),
            self.yt.url
        );
        if open {
            // Leaving supersedes a pending close.
            self.pip_close_on_map.remove(&mi);
            if expected_open {
                yt_log!("[rwm][yt] shortcut skipped: PiP is already open/in flight");
                return Ok(());
            }
            if !self.yt.present || !self.yt.active || !self.yt.playing {
                yt_log!(
                    "[rwm][yt] shortcut skipped: need an active playing YouTube tab \
                     (present={} active={} playing={})",
                    self.yt.present, self.yt.active, self.yt.playing
                );
                return Ok(());
            }
        } else {
            if !expected_open {
                yt_log!("[rwm][yt] shortcut skipped: no open PiP to close");
                return Ok(());
            }
            if !pip_open {
                // The leave chord has been sent but Zen has not mapped the PiP
                // window yet. Sending close now would race the open; wait for
                // the MapNotify and close from `manage_on` instead.
                self.pip_close_on_map.insert(mi);
                yt_log!("[rwm][yt] close deferred until the in-flight PiP maps");
                return Ok(());
            }
        }
        let keysyms = self.keysyms.clone();
        let min_keycode = self.min_keycode;
        let keycode = |keysym: u32| {
            keysyms
                .iter()
                .position(|&sym| sym == keysym)
                .map(|i| min_keycode.saturating_add(i as u8))
        };
        let (Some(control), Some(shift), Some(bracket_right)) = (
            keycode(XK_Control_L),
            keycode(XK_Shift_L),
            keycode(XK_bracketright),
        ) else {
            yt_log!("[rwm][yt] shortcut skipped: Ctrl/Shift/bracket keysym not in keymap");
            return Ok(());
        };
        match self.conn.xtest_get_version(2, 2) {
            Ok(cookie) => match cookie.reply() {
                Ok(reply) => yt_log!(
                    "[rwm][yt] XTEST present version={}.{}",
                    reply.major_version, reply.minor_version
                ),
                Err(err) => {
                    yt_log!("[rwm][yt] XTEST version reply failed: {err}");
                    return Ok(());
                }
            },
            Err(err) => {
                yt_log!("[rwm][yt] XTEST extension unavailable: {err}");
                return Ok(());
            }
        }

        let tags = self.tags_of(mi);
        let mut browsers: Vec<Window> = self
            .clients
            .iter()
            .filter(|c| {
                c.mon == mi
                    && !c.hidden
                    && !c.fs_hidden
                    && (c.tags & tags) != 0
                    && !c.pip_wallpaper
                    && Self::is_browser_class(c.wm_class.as_ref())
            })
            .map(|c| c.win)
            .collect();
        // tag()/toggletag() have already moved the browser to another tag when
        // they signal the leave edge, so keep that just-moved window as a
        // focus target even though it no longer intersects the old tagset.
        for win in [extra, target_hint].into_iter().flatten() {
            let is_browser = self.client_index_of(win).is_some_and(|idx| {
                let c = &self.clients[idx];
                !c.pip_wallpaper && Self::is_browser_class(c.wm_class.as_ref())
            });
            if is_browser && !browsers.contains(&win) {
                browsers.push(win);
            }
        }
        if browsers.is_empty() {
            yt_log!(
                "[rwm][yt] shortcut skipped: no visible browser on monitor={mi} tags={tags:#x}"
            );
            return Ok(());
        }
        let focused = match self.conn.get_input_focus() {
            Ok(cookie) => cookie.reply().map(|r| r.focus).unwrap_or(NONE),
            Err(err) => {
                yt_log!("[rwm][yt] get_input_focus failed: {err}");
                NONE
            }
        };
        // The caller has already identified the window the YouTube state
        // belongs to; never override that with whichever browser happens to
        // own X focus. Fall back to focus, a title match, then the monitor's
        // selected window.
        let mut target = target_hint.filter(|win| browsers.contains(win));
        if target.is_none() {
            for &win in &browsers {
                if self.focus_within(focused, win).unwrap_or(false) {
                    target = Some(win);
                    break;
                }
            }
        }
        if target.is_none() {
            let title = self.yt.title.trim();
            if !title.is_empty() {
                target = browsers
                    .iter()
                    .copied()
                    .find(|&win| self.client_name(win).contains(title));
            }
        }
        let selected = self.monitors.get(mi).and_then(|m| m.sel);
        let target = target
            .or_else(|| selected.filter(|win| browsers.contains(win)))
            .or_else(|| browsers.first().copied());
        // On the `in` edge this must already be Viewable: the close chord is
        // only injected after the browser has been de-iconified and mapped.
        let target_map = target.and_then(|win| {
            self.conn
                .get_window_attributes(win)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map(|attrs| attrs.map_state)
        });
        yt_log!(
            "[rwm][yt] focused=0x{focused:x} target={} map_state={target_map:?} browser_windows={}",
            target.map(|w| format!("0x{w:x}")).unwrap_or_else(|| "none".into()),
            browsers.len()
        );
        let focused_pip = self
            .clients
            .iter()
            .any(|c| c.pip_wallpaper && self.focus_within(focused, c.win).unwrap_or(false));
        let prev_selmon = self.selmon;
        // Selection to put back after a close.
        let mut restore_focus: Option<(usize, Option<Window>)> = None;
        // Always run the activation, even when the browser already owns X
        // focus. Firefox tracks "active window" from WM_TAKE_FOCUS /
        // _NET_ACTIVE_WINDOW, and drops the PiP shortcut unless it recently
        // saw that transition (an X focus change alone is not enough).
        if let Some(win) = target {
            let mon = self
                .client_index_of(win)
                .map(|idx| self.clients[idx].mon)
                .unwrap_or(mi);
            let prev_sel = self.monitors.get(mon).and_then(|m| m.sel);
            self.selmon = mon;
            self.monitors[mon].sel = Some(win);
            if let Err(err) = self.focus() {
                self.monitors[mon].sel = prev_sel;
                self.selmon = prev_selmon;
                yt_log!("[rwm][yt] focus browser failed: {err}");
                return Ok(());
            }
            self.focus_hold_until = Instant::now() + Duration::from_millis(120);
            if let Ok(cookie) = self.conn.get_input_focus() {
                let after = cookie.reply().map(|r| r.focus).unwrap_or(NONE);
                yt_log!("[rwm][yt] focus after activation=0x{after:x}");
            }
            // Firefox processes the activation asynchronously. Injecting in
            // the same server round-trip can deliver the keys before it has
            // marked the window active, which silently drops the shortcut.
            std::thread::sleep(Duration::from_millis(40));
            restore_focus = Some((mon, prev_sel));
        }
        // The workspace switch is invoked with Super/Alt (and possibly the
        // number key) still held, and that passive key grab is still active.
        // An active keyboard grab routes every key event to rwm, so the fake
        // chord would never reach the browser. Query the real key state and
        // release everything that is down; the grab ends and the browser sees
        // a clean Ctrl+Shift+] chord. The matching physical releases arrive
        // later and are harmless because the keys are already logically up.
        let keys_down = match self.conn.query_keymap() {
            Ok(cookie) => cookie.reply().map(|r| r.keys).unwrap_or([0u8; 32]),
            Err(err) => {
                yt_log!("[rwm][yt] query_keymap failed: {err}");
                [0u8; 32]
            }
        };
        let is_down = |kc: u8| {
            let byte = keys_down.get(usize::from(kc / 8)).copied().unwrap_or(0);
            byte & (1u8 << (kc % 8)) != 0
        };
        let down_keys: Vec<u8> = (0..=u8::MAX).filter(|&kc| is_down(kc)).collect();
        // Restore held modifiers after the chord so the user can keep Super
        // down and press the next workspace key without releasing it. Lock
        // keys are deliberately excluded: faking a Caps Lock press would
        // toggle the lock. Non-modifier keys (the number that triggered this
        // switch) stay released; the physical release is a no-op.
        let mut held_mods: Vec<u8> = [
            XK_Shift_L,
            XK_Shift_R,
            XK_Control_L,
            XK_Control_R,
            XK_Meta_L,
            XK_Meta_R,
            XK_Alt_L,
            XK_Alt_R,
            XK_Super_L,
            XK_Super_R,
            XK_Hyper_L,
            XK_Hyper_R,
            XK_ISO_Level3_Shift,
            XK_ISO_Level5_Shift,
        ]
        .iter()
        .filter_map(|&sym| keycode(sym))
        .filter(|&kc| is_down(kc))
        .collect();
        held_mods.sort_unstable();
        held_mods.dedup();
        yt_log!("[rwm][yt] held keycodes: {down_keys:?} modifiers={held_mods:?}");

        const KEY_PRESS: u8 = 2;
        const KEY_RELEASE: u8 = 3;
        // Release, chord and modifier restore go out as one batch. Doing them
        // back-to-back (instead of round-tripping after each event) keeps the
        // window in which a physical key release could race our restore down
        // to microseconds.
        let mut events: Vec<(u8, u8)> = Vec::with_capacity(down_keys.len() + 6 + held_mods.len());
        for &kc in &down_keys {
            events.push((KEY_RELEASE, kc));
        }
        events.extend_from_slice(&[
            (KEY_PRESS, control),
            (KEY_PRESS, shift),
            (KEY_PRESS, bracket_right),
            (KEY_RELEASE, bracket_right),
            (KEY_RELEASE, shift),
            (KEY_RELEASE, control),
        ]);
        for &kc in &held_mods {
            events.push((KEY_PRESS, kc));
        }

        let mut sent = true;
        for (event_type, detail) in events {
            if let Err(err) =
                self.conn
                    .xtest_fake_input(event_type, detail, 0, self.root, 0, 0, 0)
            {
                yt_log!("[rwm][yt] xtest_fake_input failed (type={event_type} keycode={detail}): {err}");
                sent = false;
                break;
            }
        }
        if let Err(err) = self.conn.flush() {
            yt_log!("[rwm][yt] flush after shortcut failed: {err}");
            sent = false;
        }
        // Make sure the batch is processed before the caller continues to
        // unmap/rearrange the workspace.
        if let Ok(cookie) = self.conn.get_input_focus() {
            let _ = cookie.reply();
        }
        yt_log!(
            "[rwm][yt] sent={sent} Ctrl+Shift+] keycodes control={control} shift={shift} bracket={bracket_right}"
        );
        if sent {
            if open {
                self.pip_open_requested.insert(mi);
                if let Some(win) = target {
                    self.pip_owner.insert(mi, win);
                }
            } else {
                self.pip_open_requested.remove(&mi);
            }
        }

        if let Some((mon, prev_sel)) = restore_focus {
            // On a close, focus went to the browser on purpose. Returning it
            // to the PiP overlay would only hand focus to a window that is
            // being destroyed by the chord. On an open the workspace
            // transition moves focus anyway, and leaving it on the browser
            // gives Zen time to start PiP before the old workspace unmaps.
            if !open && !focused_pip {
                self.selmon = mon;
                self.monitors[mon].sel = prev_sel;
                let _ = self.focus();
            }
        }
        self.selmon = prev_selmon;
        Ok(())
    }

    /// Resolve a pinned app's desktop entry once. A missing file is remembered
    /// so an absent app is not re-walked on every frame.
    fn dock_pinned_desc(&self, idx: usize) -> Option<crate::dock::PinnedDesktop> {
        let mut pinned = self.dock_pinned.borrow_mut();
        let rt = pinned.get_mut(idx)?;
        if !rt.desc_tried {
            rt.desc_tried = true;
            rt.desc = crate::dock::resolve_pinned(&config::DOCK_APPS[idx]);
        }
        rt.desc.clone()
    }

    fn dock_pinned_icon(&self, idx: usize) -> Option<std::sync::Arc<crate::dock::DockIcon>> {
        let mut pinned = self.dock_pinned.borrow_mut();
        let rt = pinned.get_mut(idx)?;
        if rt.icon_tried {
            return rt.icon.clone();
        }
        rt.icon_tried = true;
        if !rt.desc_tried {
            rt.desc_tried = true;
            rt.desc = crate::dock::resolve_pinned(&config::DOCK_APPS[idx]);
        }
        let desc = rt.desc.as_ref()?;
        rt.icon = crate::dock::load_pinned_icon(desc, DOCK_PINNED_ICON_BASE + idx as u64)
            .map(std::sync::Arc::new);
        rt.icon.clone()
    }

    fn dock_placeholder_icon(&self) -> std::sync::Arc<crate::dock::DockIcon> {
        if let Some(icon) = self.dock_placeholder.borrow().as_ref() {
            return icon.clone();
        }
        let icon = std::sync::Arc::new(crate::dock::placeholder_icon(DOCK_PLACEHOLDER_ICON));
        *self.dock_placeholder.borrow_mut() = Some(icon.clone());
        icon
    }

    /// Decode and cache one window's icon at dock resolution. `_NET_WM_ICON`
    /// updates clear this cache alongside the bar's smaller one.
    fn dock_window_icon(&self, win: Window) -> Option<std::sync::Arc<crate::dock::DockIcon>> {
        if let Some(cached) = self.dock_icon_cache.borrow().get(&win) {
            return cached.clone();
        }
        let icon = self
            .read_client_icon_sized(win, config::DOCK_ICON_LOAD_SIZE)
            .map(|icon| {
                std::sync::Arc::new(crate::dock::DockIcon::new(
                    icon.id,
                    icon.width,
                    icon.height,
                    icon.argb,
                ))
            });
        self.dock_icon_cache.borrow_mut().insert(win, icon.clone());
        icon
    }

    fn dock_window_item(&self, win: Window) -> Option<crate::dock::DockItem> {
        let idx = self.client_index_of(win)?;
        let c = &self.clients[idx];
        Some(crate::dock::DockItem {
            kind: crate::dock::ItemKind::Window(win),
            pinned_index: self.dock_pinned_index(c.wm_class.as_ref()),
            icon: Some(
                self.dock_window_icon(win)
                    .unwrap_or_else(|| self.dock_placeholder_icon()),
            ),
            hidden: c.hidden,
            running: true,
            focused: self.monitors[c.mon].sel == Some(win),
            urgent: c.urgent,
            size: 0.0,
            x: 0.0,
        })
    }

    /// Build one monitor's dock row: pinned apps in config order, then the
    /// remaining running windows. A pinned app contributes its actual windows
    /// when it has any on this monitor's current tag. Unless the app is marked
    /// `launcher_only_when_closed` and has a window open anywhere, it otherwise
    /// contributes a launcher, which starts a new instance in the current
    /// workspace instead of jumping to the tag that already has one open.
    /// Launchers carry no running dot, so indicators stay scoped to the current
    /// workspace.
    fn dock_build_items(&self, mi: usize) -> Vec<crate::dock::DockItem> {
        use crate::dock::{DockItem, ItemKind};
        let tags = self.tags_of(mi);
        let app_count = config::DOCK_APPS.len();
        let mut pinned_windows: Vec<Vec<Window>> = vec![Vec::new(); app_count];
        let mut pinned_anywhere = vec![false; app_count];
        let mut running: Vec<Window> = Vec::new();
        for c in &self.clients {
            if c.skip_taskbar
                || is_popup_win_type(c.win_type)
                || matches!(
                    c.win_type,
                    WinType::Desktop
                        | WinType::Dock
                        | WinType::Notification
                        | WinType::Splash
                        | WinType::Combo
                        | WinType::Dnd
                )
            {
                continue;
            }
            let current = c.mon == mi && c.tags & tags != 0;
            match self.dock_pinned_index(c.wm_class.as_ref()) {
                Some(idx) => {
                    pinned_anywhere[idx] = true;
                    if current {
                        pinned_windows[idx].push(c.win);
                    }
                }
                None => {
                    if current {
                        running.push(c.win);
                    }
                }
            }
        }

        let mut items = Vec::new();
        for idx in 0..app_count {
            if !pinned_windows[idx].is_empty() {
                for win in pinned_windows[idx].iter().copied() {
                    if let Some(item) = self.dock_window_item(win) {
                        items.push(item);
                    }
                }
            } else if !config::DOCK_APPS[idx].launcher_only_when_closed
                || !pinned_anywhere[idx]
            {
                if let Some(icon) = self
                    .dock_pinned_icon(idx)
                    .or_else(|| Some(self.dock_placeholder_icon()))
                {
                    items.push(DockItem {
                        kind: ItemKind::Pinned(idx),
                        pinned_index: None,
                        icon: Some(icon),
                        hidden: false,
                        // No dot: the app has no window on this workspace, so the
                        // running indicators are per-workspace. Switching to a tag
                        // without the app shows a plain launcher, not a grey dot.
                        running: false,
                        focused: false,
                        urgent: false,
                        size: 0.0,
                        x: 0.0,
                    });
                }
            }
        }
        for win in running {
            if let Some(item) = self.dock_window_item(win) {
                items.push(item);
            }
        }
        items
    }

    /// Advance every dock's content/visibility, rebuild its row, move/map its
    /// windows and repaint the pill. Called from `refresh()` before the bar's
    /// fullscreen early return so a hide that started before a fullscreen change
    /// still finishes and unmaps its window.
    fn refresh_docks(&mut self, now: Instant) -> Result<()> {
        self.dock_dirty = false;
        let mut keep = HashSet::new();
        let mut work = Vec::with_capacity(self.monitors.len());
        for mi in 0..self.monitors.len() {
            // On a workspace with nothing open the dock is the only thing to
            // interact with, so it stays visible without hovering or a pointer
            // trigger. Any open window brings back the usual auto-hide.
            let empty_workspace = !self.dock_workspace_has_windows(mi);
            let bottom_free = self.dock_bottom_free(mi);
            // A workspace that just became empty should not pop the dock up in
            // the same tick as the switch. Start a short grace timer instead and
            // pin the dock open only once it elapses. If the dock is already on
            // screen (hover, a reveal, another empty workspace) it stays put.
            {
                let pane = &mut self.monitors[mi].dock;
                if !empty_workspace {
                    pane.empty_since = None;
                } else if pane.empty_since.is_none() && !pane.shown {
                    pane.empty_since = Some(now);
                }
            }
            let empty_ready = match self.monitors[mi].dock.empty_since {
                Some(since) => {
                    now.saturating_duration_since(since)
                        >= Duration::from_millis(config::DOCK_EMPTY_SHOW_DELAY_MS)
                }
                None => true,
            };
            let active = self.dock_active_for(mi, empty_workspace, bottom_free);
            let items = if active {
                self.dock_build_items(mi)
            } else {
                Vec::new()
            };
            let always_shown = active
                && if empty_workspace {
                    empty_ready
                } else {
                    bottom_free
                };
            let tags = self.tags_of(mi);
            let monitor_rect = self.monitors[mi].rect;
            // The larger keep-open zone around the dock has no input window,
            // so a click there reaches the client underneath. While the dock
            // is shown and the pointer is not over one of its windows, sample
            // the pointer to keep the dock open (and the icons magnified) for
            // as long as it stays in that zone. On an empty workspace the dock
            // is pinned open and its icon window can take input over the full
            // rectangle, so no sampling is needed there.
            let poll_grace = self.monitors[mi].dock.shown
                && !always_shown
                && !self.monitors[mi].dock.hovered
                && !self.monitors[mi].dock.trigger_hovered;
            let pointer = if poll_grace {
                self.conn
                    .query_pointer(self.root)
                    .ok()
                    .and_then(|c| c.reply().ok())
            } else {
                None
            };
            let mut magnify_animating = false;
            let pane = &mut self.monitors[mi].dock;
            let keep_open = pointer.as_ref().is_some_and(|p| {
                pane.keep_open_at(
                    monitor_rect.x,
                    monitor_rect.w as i32,
                    monitor_rect.y + monitor_rect.h as i32,
                    p.root_x as i32,
                    p.root_y as i32,
                )
            });
            if poll_grace && keep_open {
                let px = pointer.as_ref().map(|p| p.root_x as f32).unwrap_or(0.0);
                pane.hide_at = None;
                pane.shown = true;
                if pane.set_cursor(Some(px)) {
                    pane.dirty = true;
                }
            }
            // Detect newly appeared items before replacing the signature/list.
            // A workspace switch normally swaps the whole row at once and the
            // icons are already established, but when the dock is still on
            // screen (a recent reveal, an empty workspace, or a switch made
            // while it is visible) the difference between the two rows is
            // animated: new icons rise, removed ones drop, and the pill width
            // slides. A hidden dock changes rows silently.
            let tags_changed = pane.known_tags != tags;
            let animate_switch = tags_changed && pane.shown && !pane.items.is_empty();
            pane.known_tags = tags;
            let new_kinds: Vec<crate::dock::ItemKind> = items.iter().map(|i| i.kind).collect();
            if (!tags_changed || animate_switch) && !pane.known_kinds.is_empty() {
                for item in &items {
                    // A pinned app's first window takes over the launcher's
                    // slot, so that icon is already on screen and must not rise.
                    // Additional windows of the same app appear beside the
                    // existing window icons and do animate in.
                    let replaces_launcher = crate::dock::replaces_launcher(item, &pane.items);
                    if item.kind.enters()
                        && !replaces_launcher
                        && !pane.known_kinds.contains(&item.kind)
                        && !pane.enter.iter().any(|e| e.kind == item.kind)
                    {
                        pane.enter.push(crate::dock::EnterAnim {
                            kind: item.kind,
                            started: now,
                        });
                    }
                }
            }
            // A window icon that left the row (the app was closed or the window
            // moved away) drops out of the dock. Pinned launchers swap without
            // falling, and a hidden dock changes rows silently. The last icon
            // of a dock that is about to disappear does not need an animation
            // either.
            if active && (!tags_changed || animate_switch) && !items.is_empty() {
                for old in &pane.items {
                    // Closing the last window of a pinned app brings its
                    // launcher back in the same slot; that icon stays put. When
                    // another window remains, the closed window's icon drops.
                    let replaces_with_launcher = crate::dock::replaced_by_launcher(old, &new_kinds);
                    if !matches!(old.kind, crate::dock::ItemKind::Window(_))
                        || new_kinds.contains(&old.kind)
                        || replaces_with_launcher
                        || pane.exit.iter().any(|e| e.item.kind == old.kind)
                    {
                        continue;
                    }
                    pane.exit.push(crate::dock::ExitAnim {
                        item: old.clone(),
                        center_offset: old.x + old.size / 2.0 - pane.win_w as f32 / 2.0,
                        started: now,
                    });
                }
            }
            // First time we see items (startup/monitor init) - don't animate
            // everything in from the bottom.
            pane.known_kinds = new_kinds;
            let content_changed = pane.set_items(items);
            if tags_changed && !animate_switch {
                // A hidden dock's row changed on a workspace switch; there is
                // nothing on screen to animate.
                pane.slide = None;
                pane.exit.clear();
            }
            pane.enter
                .retain(|e| !e.finished(now) && pane.items.iter().any(|it| it.kind == e.kind));
            pane.exit.retain(|e| !e.finished(now));
            // Reserve headroom above the tallest icon for the launch bounce so
            // a magnified, bouncing icon is never clipped by the icon window.
            pane.win_h = (config::DOCK_ICON_MAX.max(config::DOCK_ICON_SIZE)
                + 2 * config::DOCK_PADDING
                + config::DOCK_LAUNCH_BOUNCE)
                .max(1);
            // Background is bottom-aligned and sized to the resting (small)
            // icon plus equal `DOCK_PADDING` above and below, so the icons sit
            // centred vertically in the bar at rest.
            pane.bg_h = (config::DOCK_ICON_SIZE + 2 * config::DOCK_PADDING).max(1);
            if pane.items.is_empty() {
                pane.hide_at = None;
                pane.shown = false;
                pane.exit.clear();
            } else if always_shown || keep_open || pane.hovered || pane.trigger_hovered {
                pane.hide_at = None;
                pane.shown = true;
            } else if pane.shown && pane.hide_at.is_none() {
                // The workspace just became non-empty while the dock was pinned
                // open, and the pointer is away. Resume the normal auto-hide
                // instead of leaving the dock up until the next hover.
                pane.hide_at =
                    Some(now + Duration::from_millis(config::DOCK_HIDE_DELAY_MS));
            }
            if let Some(at) = pane.hide_at {
                if now >= at {
                    pane.hide_at = None;
                    if !pane.hovered && !pane.trigger_hovered && !keep_open {
                        pane.shown = false;
                    }
                }
            }
            let pointer_inside = pane.hovered || pane.trigger_hovered || keep_open;
            if !pane.shown {
                pane.hovered = false;
                pane.trigger_hovered = false;
                pane.cursor_x = None;
                pane.magnify = 0.0;
                pane.magnify_anim = None;
                pane.grace = false;
                pane.press = None;
                pane.loading = None;
            } else {
                // Ramp the cursor-driven growth in and out instead of snapping
                // between rest and magnified sizes on the first/last frame.
                pane.set_pointer_inside(pointer_inside, now);
                let magnifying = pane.magnify_anim.is_some();
                pane.step_magnify(now);
                magnify_animating = magnifying || pane.magnify_anim.is_some();
                if !pointer_inside && pane.magnify_anim.is_none() {
                    // Settle the icons once the ramp has returned to rest.
                    if pane.set_cursor(None) {
                        pane.dirty = true;
                    }
                }
            }
            // Keep sampling while the pointer is away from the dock windows,
            // including during the hide delay, so moving back into the
            // click-through zone cancels the hide instead of requiring a trip
            // to the trigger strip.
            pane.grace = poll_grace && pane.shown;
            pane.always_shown = always_shown;
            // End a launch bounce once the app has a window on this workspace
            // (its item is no longer the pinned launcher) or after a timeout.
            if let Some(launch) = pane.loading {
                let still_launching = pane
                    .items
                    .iter()
                    .any(|it| it.kind == crate::dock::ItemKind::Pinned(launch.idx));
                let expired = now.saturating_duration_since(launch.started)
                    >= Duration::from_millis(config::DOCK_LAUNCH_TIMEOUT_MS);
                if !still_launching || expired {
                    pane.loading = None;
                }
            }
            // A press on an item that disappeared (window closed, tag change)
            // must not leave the icon stuck in the pressed look. A finished
            // release animation is dropped so no frames are scheduled.
            if let Some(press) = pane.press
                && (!pane.items.iter().any(|it| it.kind == press.kind)
                    || (!press.down && press.finished(now)))
            {
                pane.press = None;
            }
            let monitor_center = monitor_rect.x + monitor_rect.w as i32 / 2;
            pane.layout(monitor_center, monitor_rect.w as i32);
            let enter_animating = pane.enter.iter().any(|e| !e.finished(now));
            let animating = pane.loading.is_some()
                || pane
                    .press
                    .as_ref()
                    .is_some_and(|p| !p.finished(now))
                || magnify_animating
                || enter_animating
                || !pane.exit.is_empty()
                || pane.slide.is_some();
            for item in &pane.items {
                if let Some(icon) = &item.icon {
                    keep.insert(icon.id);
                }
            }
            for exit in &pane.exit {
                if let Some(icon) = &exit.item.icon {
                    keep.insert(icon.id);
                }
            }
            work.push((mi, content_changed || pane.dirty || animating));
        }
        // Release source pictures of windows that left every dock.
        self.dock_drw.retain_dock_icons(&keep);
        for (mi, content_changed) in work {
            self.update_dock_window(mi, content_changed)?;
        }
        Ok(())
    }

    /// Apply one dock's geometry, mapping and input shape, then draw it when
    /// the dock is on screen.
    fn update_dock_window(&mut self, mi: usize, _redraw: bool) -> Result<()> {
        let rect = self.monitors[mi].rect;
        let (
            bg,
            icons,
            trigger,
            win_w,
            win_h,
            shown,
            always_shown,
            panel,
            item_count,
            trigger_w,
            mut mapped,
            mut trigger_mapped,
            mut shape,
        ) = {
            let pane = &self.monitors[mi].dock;
            (
                pane.bg,
                pane.icons,
                pane.trigger,
                pane.win_w,
                pane.win_h,
                pane.shown,
                pane.always_shown,
                pane.panel,
                pane.items.len(),
                (pane.resting_width() + 2 * config::DOCK_TRIGGER_EXTRA_W)
                    .min(rect.w as i32)
                    .max(1),
                pane.mapped,
                pane.trigger_mapped,
                pane.shape,
            )
        };
        if bg == 0 || icons == 0 || trigger == 0 {
            return Ok(());
        }

        let bottom = rect.y + rect.h as i32;
        let win_x = rect.x + (rect.w as i32 - win_w) / 2;
        let win_y = bottom - config::DOCK_BOTTOM_MARGIN - win_h;
        let want_trigger = item_count > 0;
        let mut newly_mapped = false;
        // All dock windows are borderless. The trigger is InputOnly, where X
        // rejects any `border-width` in a ConfigureWindow with BadMatch, so
        // configure it with no border field at all.
        //
        // The trigger is only the bottom gap strip, wide enough to catch a
        // hover near the dock's footprint. It stays there whether the dock is
        // shown or hidden. It deliberately does not grow over the client area:
        // the larger keep-open zone is sampled from the pointer instead, so a
        // click beside or above the bar reaches the client underneath. It is
        // also stacked below every client (see `raise_bar_layer`), so a click
        // on the strip itself reaches a client covering the gap.
        if want_trigger {
            let tw = trigger_w.min(rect.w as i32);
            let (tx, ty, tw, th) = (
                rect.x + (rect.w as i32 - tw) / 2,
                bottom - config::DOCK_BOTTOM_MARGIN,
                tw,
                config::DOCK_BOTTOM_MARGIN,
            );
            self.configure_cached(trigger, tx, ty, tw, th, None)?;
            if !trigger_mapped {
                self.set_mapped(trigger, true)?;
                trigger_mapped = true;
                newly_mapped = true;
                // MapWindow puts a new window on top. Drop it below every
                // client right away (not only in `raise_bar_layer` further
                // down) so it never holds a click even for one server pass.
                self.conn.configure_window(
                    trigger,
                    &ConfigureWindowAux::new().stack_mode(StackMode::BELOW),
                )?;
            }
        } else if trigger_mapped {
            self.set_mapped(trigger, false)?;
            trigger_mapped = false;
        }

        let show = item_count > 0 && shown;
        let first_show = show && !mapped;
        if show {
            // The background window is only as tall as the translucent bar
            // (`bg_h`, bottom-aligned) rather than the full icon window. This
            // keeps compositor effects (blur/glass/shadows that follow the
            // window rectangle) from stretching the visible background to the
            // full icon-window height. The icon window stays full height so
            // magnified icons can extend above the background.
            let bg_y = panel.1;
            let bg_h = panel.3.max(1);
            self.configure_cached(bg, win_x, win_y + bg_y, win_w, bg_h, None)?;
            self.configure_cached(icons, win_x, win_y, win_w, win_h, None)?;
            // Paint whenever the dock is shown. The icon window is ARGB and
            // transparent, so any lost/undrawn buffer looks like the icons
            // vanished while the background stays visible. Repainting on every
            // refresh keeps an always-shown empty-workspace dock intact.
            self.draw_dock(mi)?;
            if first_show {
                self.set_mapped(bg, true)?;
                self.set_mapped(icons, true)?;
                mapped = true;
                newly_mapped = true;
                // Repaint after map in case the server discarded the pre-map draw.
                self.draw_dock(mi)?;
            }
        } else if mapped {
            self.set_mapped(bg, false)?;
            self.set_mapped(icons, false)?;
            mapped = false;
        }
        if newly_mapped {
            self.raise_bar_layer(mi)?;
        }

        // The background window is input-transparent: an empty input shape
        // makes clicks pass through it to the icon window or clients below.
        //
        // Normally the icon window only accepts input over the visible bar
        // (the background rectangle). Its invisible headroom above the bar,
        // where magnified icons and the launch bounce draw, stays
        // click-through: the pointer is polled there instead (see
        // `keep_open_at`). On an empty workspace the dock is pinned open and
        // nothing sits underneath, so the icon window may take input across
        // its full rectangle and hover-driven magnification starts as soon as
        // the pointer enters the headroom.
        let want_shape = if always_shown {
            (0, 0, win_w, win_h)
        } else {
            (panel.0, panel.1, panel.2, panel.3)
        };
        if item_count > 0 && shape != want_shape {
            // Empty input shape on bg so it never intercepts pointer events.
            if let Ok(cookie) =
                self.conn
                    .shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, bg, 0, 0, &[])
            {
                let _ = cookie.check();
            }
            // Input shape only over the visible bar on the icon window.
            let rects = [Rectangle {
                x: want_shape.0.max(0) as i16,
                y: want_shape.1.max(0) as i16,
                width: want_shape.2.max(1) as u16,
                height: want_shape.3.max(1) as u16,
            }];
            if let Ok(cookie) = self.conn.shape_rectangles(
                SO::SET,
                SK::INPUT,
                ClipOrdering::UNSORTED,
                icons,
                0,
                0,
                &rects,
            ) {
                let _ = cookie.check();
            }
            shape = want_shape;
        }

        {
            let pane = &mut self.monitors[mi].dock;
            pane.win_x = win_x;
            pane.win_y = win_y;
            pane.mapped = mapped;
            pane.trigger_mapped = trigger_mapped;
            pane.shape = shape;
            if show {
                pane.dirty = false;
            }
        }
        Ok(())
    }

    fn draw_dock(&mut self, mi: usize) -> Result<()> {
        let (bg, icons, win_w, win_h, panel, items, press, loading, enter, exit) = {
            let pane = &self.monitors[mi].dock;
            (
                pane.bg,
                pane.icons,
                pane.win_w,
                pane.win_h,
                pane.panel,
                pane.items.clone(),
                pane.press,
                pane.loading,
                pane.enter.clone(),
                pane.exit.clone(),
            )
        };
        if bg == 0 || icons == 0 || win_w <= 0 || win_h <= 0 {
            return Ok(());
        }
        let w = win_w as u32;
        let h = win_h as u32;
        let (_px, py, pw, ph) = panel;
        let now = Instant::now();

        // Running-indicator dots: the active color is the workspace (tag)
        // indicator color; a window that is not mapped on this workspace gets
        // the idle grey instead. Icons are no longer dimmed for hidden windows.
        let dot_size = config::DOCK_DOT_SIZE.max(1) as u32;
        let tags = self.tags_of(mi);
        let tag_index = if tags == 0 {
            0
        } else {
            (tags.trailing_zeros() as usize).min(crate::bar::TAGS.saturating_sub(1))
        };

        // Build cache key for the icons window. The key captures all visual state
        // so unchanged docks skip the full repaint.
        let mut key = String::with_capacity(256);
        let _ = write!(&mut key, "win:{w}:{h}:{pw}:{ph}:{tag_index}");
        for item in &items {
            let icon_id = item.icon.as_ref().map_or(0, |i| i.id);
            let _ = write!(
                &mut key,
                "|i:{:?}:{:.1}:{:.1}:{}:{}:{}",
                item.kind, item.x, item.size, item.running, item.hidden, icon_id
            );
        }
        if let Some(p) = press {
            let _ = write!(&mut key, "|press:{:?}:{:.3}", p.kind, p.scale(now));
        }
        if let Some(l) = loading {
            let _ = write!(&mut key, "|load:{}:{:.0}", l.idx, l.offset(now));
        }
        for e in &enter {
            let _ = write!(
                &mut key,
                "|enter:{:?}:{:.0}",
                e.kind,
                e.offset(now, config::DOCK_ICON_SIZE + 2 * config::DOCK_PADDING)
            );
        }
        for e in &exit {
            if !e.finished(now) {
                let _ = write!(
                    &mut key,
                    "|exit:{:?}:{:.1}:{:.1}:{:.0}",
                    e.item.kind,
                    e.center_offset,
                    e.alpha(now),
                    e.offset(now)
                );
            }
        }

        // Check if icons window needs redraw. Background is cheap (solid fill)
        // so always draw it; icons are the expensive path.
        let forced = self.force_windows.borrow().contains(&icons);
        let icons_changed = self.dock_drawn.borrow().get(&icons).map(String::as_str) != Some(&key);
        if !forced && !icons_changed {
            return Ok(());
        }

        // Background pass: flat translucent fill on the ARGB bg window.
        let bg_w = pw.max(1) as u32;
        let bg_h = ph.max(1) as u32;
        self.dock_drw.resize(bg_w, bg_h);
        self.dock_drw.clear();
        if pw > 0 && ph > 0 {
            let fill = crate::dock::panel_pixels(bg_w, bg_h);
            self.dock_drw.composite_argb(&fill, bg_w, bg_h, 0, 0);
        }
        if self.dock_argb {
            // One Src composite, not map_argb's clear+composite. yserver can
            // present between the two requests, which makes the panel flash on
            // every animated frame.
            self.dock_drw.present_picture(
                self.dock_drw.picture(),
                bg as x11::xlib::Window,
                self.finder_argb_visual_ptr,
                bg_w,
                bg_h,
            );
        } else {
            self.dock_drw.map(bg as x11::xlib::Window, bg_w, bg_h);
        }

        // Icons pass: transparent window, draws only icons and indicators.
        self.dock_drw.resize(w, h);
        self.dock_drw.clear();

        // Compute indicator colors once.
        let fg = crate::bar::scheme_tag(tag_index).fg;
        let to_u8 = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        let active_color = [to_u8(fg[0]), to_u8(fg[1]), to_u8(fg[2]), 255];
        let active_dot = crate::dock::indicator_pixels(dot_size, active_color);
        let idle_dot = crate::dock::indicator_pixels(dot_size, config::DOCK_DOT_IDLE);
        let icon_bottom = py + ph - config::DOCK_PADDING;
        let dot_y = icon_bottom + (config::DOCK_PADDING - config::DOCK_DOT_SIZE).max(0) / 2;

        // Draw exiting icons first (they fall behind the sliding row).
        for e in &exit {
            if e.finished(now) {
                continue;
            }
            let Some(icon) = e.item.icon.as_ref() else {
                continue;
            };
            let alpha = e.alpha(now).clamp(0.0, 1.0);
            if alpha <= 0.001 {
                continue;
            }
            let draw_size = e.item.size.max(1.0);
            let iw = draw_size.round().max(1.0) as u32;
            let ih = (draw_size.round() as i32).max(1).min(win_h);
            let max_left = win_w.saturating_sub(iw as i32);
            let left = (win_w as f32 / 2.0 + e.center_offset - draw_size / 2.0)
                .round()
                .max(0.0)
                .min(max_left as f32) as i32;
            let iy = icon_bottom - ih + e.offset(now).round() as i32;
            if iy >= win_h as i32 || iy + ih <= 0 || left >= win_w || left + iw as i32 <= 0 {
                continue;
            }
            let Some(source) = self.dock_drw.dock_icon_picture(
                icon.id,
                &icon.pixels,
                icon.width,
                icon.height,
            ) else {
                continue;
            };
            self.dock_drw.draw_dock_icon(
                source, icon.width, icon.height, left, iy, iw, ih as u32, alpha,
            );
        }

        // Draw normal items.
        for item in items {
            let Some(icon) = item.icon.as_ref() else {
                continue;
            };
            let scale = match press {
                Some(p) if p.kind == item.kind => p.scale(now),
                _ => 1.0,
            }
            .clamp(0.0, 1.02);
            let fade = if scale >= 1.0 {
                1.0
            } else {
                let t = ((scale - config::DOCK_PRESS_SCALE)
                    / (1.0 - config::DOCK_PRESS_SCALE))
                    .clamp(0.0, 1.0);
                config::DOCK_PRESS_ALPHA + (1.0 - config::DOCK_PRESS_ALPHA) * t
            };
            let draw_size = item.size * scale;
            let left = (item.x + (item.size - draw_size) / 2.0).round() as i32;
            let right = (left as f32 + draw_size).round() as i32;
            let iw = (right - left).max(1);
            let ih = (draw_size.round() as i32).max(1).min(win_h);
            let bounce = match loading {
                Some(l) if item.kind == crate::dock::ItemKind::Pinned(l.idx) => {
                    l.offset(now).round() as i32
                }
                _ => 0,
            };
            let enter_off = enter
                .iter()
                .find(|e| e.kind == item.kind)
                .map(|e| {
                    e.offset(now, config::DOCK_ICON_SIZE + 2 * config::DOCK_PADDING)
                        .round() as i32
                })
                .unwrap_or(0);
            let iy = icon_bottom - ih + bounce + enter_off;
            let Some(source) = self.dock_drw.dock_icon_picture(
                icon.id,
                &icon.pixels,
                icon.width,
                icon.height,
            ) else {
                continue;
            };
            self.dock_drw.draw_dock_icon(
                source, icon.width, icon.height, left, iy, iw as u32, ih as u32, fade,
            );

            if item.running {
                let dot = if item.hidden { &idle_dot } else { &active_dot };
                let cx = item.x + item.size / 2.0;
                let dot_x = (cx - dot_size as f32 / 2.0).round() as i32;
                self.dock_drw.composite_argb(dot, dot_size, dot_size, dot_x, dot_y);
            }
        }

        if self.dock_argb {
            // See the background pass above: a single Src composite keeps the
            // transparent icon layer from flickering while it animates.
            self.dock_drw.present_picture(
                self.dock_drw.picture(),
                icons as x11::xlib::Window,
                self.finder_argb_visual_ptr,
                w,
                h,
            );
        } else {
            self.dock_drw.map(icons as x11::xlib::Window, w, h);
        }

        // Record what was drawn and clear the force flag if set.
        self.dock_drawn.borrow_mut().insert(icons, key);
        self.force_windows.borrow_mut().remove(&icons);
        Ok(())
    }

    fn dock_monitor_win(&self, win: Window) -> Option<(usize, bool)> {
        self.monitors
            .iter()
            .position(|m| m.dock.bg == win || m.dock.icons == win || m.dock.trigger == win)
            .map(|mi| (mi, self.monitors[mi].dock.trigger == win))
    }

    fn dock_enter(&mut self, e: &EnterNotifyEvent) -> Result<bool> {
        let Some((mi, trigger)) = self.dock_monitor_win(e.event) else {
            return Ok(false);
        };
        self.activate_monitor_at(e.root_x as i32, e.root_y as i32)?;
        let pane = &mut self.monitors[mi].dock;
        if trigger {
            pane.trigger_hovered = true;
        } else {
            pane.hovered = true;
        }
        pane.hide_at = None;
        pane.dirty = true;
        pane.shown = true;
        // Cursor in root coordinates; `layout` anchors magnification to the
        // monitor centre in root space, so the window offset must not appear.
        let _ = pane.set_cursor(Some(e.root_x as f32));
        self.dock_dirty = true;
        Ok(true)
    }

    fn dock_leave(&mut self, e: &LeaveNotifyEvent) -> Result<bool> {
        let Some((mi, trigger)) = self.dock_monitor_win(e.event) else {
            return Ok(false);
        };
        let pane = &mut self.monitors[mi].dock;
        if trigger {
            pane.trigger_hovered = false;
        } else {
            pane.hovered = false;
        }
        // The pointer may still be in the larger keep-open zone around the
        // dock; sample it from `refresh_docks` instead of catching it with an
        // input window, so clicks there reach the client underneath.
        if !pane.hovered && !pane.trigger_hovered && pane.shown {
            pane.hide_at = Some(Instant::now() + Duration::from_millis(config::DOCK_HIDE_DELAY_MS));
        }
        pane.dirty = true;
        self.dock_dirty = true;
        Ok(true)
    }

    fn dock_motion(&mut self, e: &MotionNotifyEvent) -> Result<bool> {
        let Some((mi, _)) = self.dock_monitor_win(e.event) else {
            return Ok(false);
        };
        let pane = &mut self.monitors[mi].dock;
        let _ = pane.set_cursor(Some(e.root_x as f32));
        pane.hide_at = None;
        pane.dirty = true;
        pane.shown = true;
        self.dock_dirty = true;
        Ok(true)
    }

    fn dock_button(&mut self, e: &ButtonPressEvent) -> Result<bool> {
        let Some((mi, _)) = self.dock_monitor_win(e.event) else {
            return Ok(false);
        };
        if e.detail != 1 {
            return Ok(true);
        }
        let (win_x, win_y) = {
            let pane = &self.monitors[mi].dock;
            (pane.win_x, pane.win_y)
        };
        let x = (e.root_x as i32 - win_x) as f32;
        let y = (e.root_y as i32 - win_y) as f32;
        let kind = self.monitors[mi].dock.item_at(x, y);
        let Some(kind) = kind else {
            self.dock_dirty = true;
            return Ok(true);
        };
        // Press feedback only: the icon eases down to a smaller, faded look
        // while held. The click itself fires on release, so a press can still
        // be cancelled by dragging off the icon.
        let now = Instant::now();
        let pane = &mut self.monitors[mi].dock;
        let from = pane
            .press
            .filter(|p| p.kind == kind)
            .map(|p| p.scale(now))
            .unwrap_or(1.0);
        pane.press = Some(crate::dock::PressAnim::down(kind, now, from));
        pane.dirty = true;
        self.dock_dirty = true;
        Ok(true)
    }

    /// Run a dock item's action. Called when the mouse button is released over
    /// the same icon it was pressed on. `shift` re-runs the app's `.desktop`
    /// entry instead of toggling hide/unhide on a running-window icon.
    fn dock_activate(
        &mut self,
        mi: usize,
        kind: crate::dock::ItemKind,
        shift: bool,
    ) -> Result<()> {
        match kind {
            crate::dock::ItemKind::Pinned(idx) => self.dock_launch(mi, idx, true),
            crate::dock::ItemKind::Window(win) => {
                if shift {
                    // Shift+click re-opens the app from its `.desktop` file
                    // rather than hiding or restoring the window. Apps that
                    // are not pinned have no entry to run, so fall back to
                    // bringing their window forward.
                    match self.dock_pinned_index_of_window(win) {
                        Some(idx) => self.dock_launch(mi, idx, false),
                        None => self.dock_open_window(win)?,
                    }
                } else {
                    let hidden = self
                        .client_index_of(win)
                        .is_some_and(|idx| self.clients[idx].hidden);
                    if hidden {
                        self.restore_client(win)?;
                    } else {
                        // Hide exactly this window, without selecting or focusing
                        // it first: an unfocused icon is a direct hide target too.
                        self.set_hidden(win, true)?;
                        self.arrange()?;
                    }
                }
            }
        }
        self.dock_dirty = true;
        Ok(())
    }

    /// Launch a pinned app's desktop entry. `bounce` starts the launcher
    /// bounce until the app's window appears; it only applies to a launcher
    /// icon (the window icon is already on screen).
    fn dock_launch(&mut self, mi: usize, idx: usize, bounce: bool) {
        let Some(desc) = self.dock_pinned_desc(idx) else {
            return;
        };
        match crate::dock::launch_pinned(&desc) {
            Ok(()) => {
                if bounce {
                    // Bounce under the icon until the app's window shows up on
                    // this workspace (or the timeout expires).
                    self.monitors[mi].dock.loading = Some(crate::dock::LaunchAnim {
                        idx,
                        started: Instant::now(),
                    });
                }
            }
            Err(err) => eprintln!("rwm: dock launch failed: {err}"),
        }
    }

    /// The configured pinned-app index for a running client, if any. Used to
    /// find the desktop entry when Shift+clicking a window icon.
    fn dock_pinned_index_of_window(&self, win: Window) -> Option<usize> {
        let idx = self.client_index_of(win)?;
        self.dock_pinned_index(self.clients[idx].wm_class.as_ref())
    }

    /// Bring a running-window icon's window forward. A hidden window is
    /// restored (including a tag/monitor switch when needed); a visible one is
    /// selected and focused, and floating windows are raised above the tiling
    /// just like a deliberate activation.
    fn dock_open_window(&mut self, win: Window) -> Result<()> {
        let Some(idx) = self.client_index_of(win) else {
            return Ok(());
        };
        if self.clients[idx].hidden {
            return self.restore_client(win);
        }
        let (mon, floating) = (self.clients[idx].mon, self.clients[idx].floating);
        self.selmon = mon;
        self.monitors[mon].sel = Some(win);
        self.focus()?;
        if floating {
            self.raise_floating(win)?;
        }
        Ok(())
    }

    /// End any dock icon press, and fire the click when the button is released
    /// over the icon it was pressed on. Called for every button release,
    /// including ones outside the dock, so a press cannot stay stuck when the
    /// pointer moves off. Returns whether the event belonged to the dock.
    fn dock_release(&mut self, e: &ButtonReleaseEvent) -> Result<bool> {
        let on_dock = self.dock_monitor_win(e.event);
        let shift = u16::from(e.state) & crate::keys::MOD_SHIFT != 0;
        let now = Instant::now();
        let mut changed = false;
        let mut action = None;
        for mi in 0..self.monitors.len() {
            let Some(press) = self.monitors[mi].dock.press else {
                continue;
            };
            if !press.down {
                continue;
            }
            // Always animate back to normal, even if the pointer left.
            self.monitors[mi].dock.press = Some(press.release(now));
            self.monitors[mi].dock.dirty = true;
            changed = true;
            if e.detail == 1 && on_dock.is_some_and(|(m, _)| m == mi) {
                let pane = &self.monitors[mi].dock;
                let x = (e.root_x as i32 - pane.win_x) as f32;
                let y = (e.root_y as i32 - pane.win_y) as f32;
                if pane.item_at(x, y) == Some(press.kind) {
                    action = Some((mi, press.kind, shift));
                }
            }
        }
        if changed {
            self.dock_dirty = true;
        }
        if let Some((mi, kind, shift)) = action {
            self.dock_activate(mi, kind, shift)?;
        }
        Ok(on_dock.is_some())
    }

    /// dwm's `drawbar()` for each shown monitor.  Layout is handled by the
    /// shared `draw_bar()` pipeline which emits per-section render commands.
    /// The X11 adapter executes those commands into each section's window.
    pub fn draw_bars(&mut self) -> Result {
        self.conn.flush()?;
        self.mpris_marker_rect = None;
        let bh = self.bar_h().max(1);
        let status_key = self.bar_status.key();
        let mut key = String::with_capacity(128);
        for mi in 0..self.monitors.len() {
            if !self.monitors[mi].showbar {
                continue;
            }
            // Fullscreen client covers the monitor; `resize_bar_win()`
            // already unmapped every bar section.  Do not draw or remap
            // them — the visible fullscreen window must own the whole
            // output, matching the original X11 dwm behaviour.
            if self.monitor_fullscreen(mi) {
                continue;
            }
            let m = &self.monitors[mi];
            let occupied = self
                .clients
                .iter()
                .filter(|c| c.mon == mi)
                .fold(0, |acc, c| acc | c.tags);
            let title = m.sel.map(|w| self.client_name(w));
            let icon = m.sel.and_then(|w| self.client_icon(w));
            let icon_id = icon.as_ref().map_or(0, |i| i.id);
            let _focused = mi == self.selmon;
            let b = self.barwidths(mi);
            let (barwin, titlewin, kbwin, rightwin, marker_win) = (
                m.barwin,
                m.bartitlewin,
                m.barkbwin,
                m.barrightwin,
                m.mpris_markerwin,
            );
            let selected = self
                .preview_selected_tags(mi)
                .unwrap_or_else(|| self.tags_of(mi));
            let kbstr = &self.kbstr;
            let status = &self.bar_status;
            let player = &self.mpris;
            let (scroll, progress, marker_hovered) = (
                self.mpris_scroll_px,
                self.mpris.current_progress(),
                self.mpris_marker_hovered,
            );

            // --- Shared bar layout & commands ---
            // Upload the client icon so the Image command resolves.
            if let Some(icon) = &icon {
                let _ = self.drw.client_icon_picture(icon);
            }
            let tray_w = self.tray_width(mi);
            let clock_text_w = self.metrics.text_width(&self.clock) + 2 * CLOCKPAD;
            let input = BarLayoutInput {
                monitor_x: m.wx,
                monitor_w: m.ww,
                bar_y: m.by,
                bar_h: bh,
                gaps_ov: m.gaps.ov,
                widths: b,
                tray_width: tray_w,
                clock_text_width: clock_text_w,
                extra_left: self.clock_left_extra(mi),
                extra_right: self.clock_right_extra(mi),
            };
            let (placement, cmds) = draw_bar(
                &self.metrics,
                &input,
                occupied,
                selected,
                title.as_deref(),
                kbstr,
                Some(status),
                icon.as_ref().map(|i| crate::ui::bar::BarIcon { resource: crate::render::commands::ResourceId(i.id), width: i.width, height: i.height }),
                scroll,
                progress,
            );

            // Place and map bar windows per the shared placement.
            self.place_cached(m.barwin, placement.tags.x, placement.tags.y, placement.tags.w as i32, placement.tags.h as i32)?;
            self.set_mapped(m.barwin, true)?;
            self.place_cached(m.bartitlewin, placement.title.x, placement.title.y, placement.title.w as i32, placement.title.h as i32)?;
            self.set_mapped(m.bartitlewin, true)?;
            self.place_cached(m.barkbwin, placement.kb.x, placement.kb.y, placement.kb.w as i32, placement.kb.h as i32)?;
            self.set_mapped(m.barkbwin, true)?;

            // Tags section — uses `execute_commands` via `tags()` adapter.
            {
                let tw = placement.tags.w.max(1) as u32;
                key.clear();
                let _ = write!(&mut key, "tags:{tw}:{occupied}:{selected}");
                if self.section_changed(barwin, &key) {
                    self.drw.resize(tw, bh as u32);
                    if let Err(err) = self.drw.execute_commands(&self.metrics, &cmds.tags) {
                        eprintln!("rwm: tags bar adapter: {err}");
                    }
                    self.drw.map(barwin as x11::xlib::Window, tw, bh as u32);
                    self.bar_drawn.borrow_mut().insert(barwin, key.clone());
                }
            }

            // Title section — uses `execute_commands` via `title()` adapter.
            {
                let tlw = placement.title.w.max(1) as u32;
                key.clear();
                let _ = write!(&mut key, "title:{tlw}:{title:?}:{icon_id}");
                if self.section_changed(titlewin, &key) {
                    self.drw.resize(tlw, bh as u32);
                    if let Err(err) = self.drw.execute_commands(&self.metrics, &cmds.title) {
                        eprintln!("rwm: title bar adapter: {err}");
                    }
                    self.drw.map(titlewin as x11::xlib::Window, tlw, bh as u32);
                    self.bar_drawn.borrow_mut().insert(titlewin, key.clone());
                }
            }

            // Keyboard layout section.
            {
                let kw = placement.kb.w.max(1) as u32;
                key.clear();
                let _ = write!(&mut key, "kb:{kw}:{kbstr}");
                if self.section_changed(kbwin, &key) {
                    self.drw.resize(kw, bh as u32);
                    if let Err(err) = self.drw.execute_commands(&self.metrics, &cmds.kb) {
                        eprintln!("rwm: kb bar adapter: {err}");
                    }
                    self.drw.map(kbwin as x11::xlib::Window, kw, bh as u32);
                    self.bar_drawn.borrow_mut().insert(kbwin, key.clone());
                }
            }

            // Right / status section.
            if mi == self.selmon && self.mpris_hovered && self.mpris.present {
                self.stack_mpris_bar(mi, true)?;
                self.mpris_bar_raised.borrow_mut()[mi] = true;
                let rw = placement.right.w.max(1) as u32;
                let ph = (bh * 2) as u32;
                let (marker_x, marker_y, marker_w, marker_h) =
                    crate::bar::mpris_knob(rw as i32, bh, player.volume, marker_hovered);
                let x = self.rightbar_x(mi) + marker_x;
                let y = m.by + marker_y;
                self.place_cached(marker_win, x, y, marker_w, marker_h)?;
                self.set_mapped(marker_win, true)?;
                self.mpris_marker_rect = Some((x, y, marker_w, marker_h));
                self.drw.resize(rw, ph);
                // Build MPRIS panel commands via the shared command pipeline.
                // Pass artwork so the command pipeline can generate the Artwork
                // command for cover-art + gradient rendering in the X11 adapter.
                let artwork = player
                    .artwork
                    .as_ref()
                    .and_then(|art| {
                        if art.width > 0 && art.height > 0 && art.rgba.len() >= art.width * art.height * 4 {
                            Some(crate::render::commands::ArtworkRef {
                                rgba: art.rgba.clone(),
                                cover_w: art.width as u32,
                                cover_h: art.height as u32,
                            })
                        } else {
                            None
                        }
                    });
                let panel_cmds = mpris_panel_commands(
                    &self.metrics,
                    rw as i32,
                    bh,
                    status,
                    player.volume,
                    artwork,
                    player.playing,
                    scroll,
                    progress,
                );
                if let Err(e) = self.drw.execute_commands(&self.metrics, &panel_cmds) {
                    eprintln!("rwm: mpris panel commands: {e}");
                }
                self.drw.map(rightwin as x11::xlib::Window, rw, ph);
                self.bar_drawn.borrow_mut().remove(&rightwin);
            } else {
                let was_raised = self.mpris_bar_raised.borrow()[mi];
                if was_raised {
                    self.stack_mpris_bar(mi, false)?;
                    self.mpris_bar_raised.borrow_mut()[mi] = false;
                }
                self.set_mapped(marker_win, false)?;
                let rw = placement.right.w.max(1) as u32;
                let progress_key = progress.map(|p| (p * 10_000.0) as u32);
                key.clear();
                let _ = write!(
                    &mut key,
                    "status:{rw}:{bh}:{status_key}:{scroll}:{progress_key:?}"
                );
                if self.section_changed(rightwin, &key) {
                    self.drw.resize(rw, bh as u32);
                    // Use the shared command pipeline for both built-in and custom
                    // status. Custom status markup is parsed and emitted as
                    // GlyphRun/ScrollText commands by status_commands() (ui/bar.rs).
                    if let Err(err) = self.drw.execute_commands(&self.metrics, &cmds.status) {
                        eprintln!("rwm: status bar adapter: {err}");
                    }
                    self.drw.map(rightwin as x11::xlib::Window, rw, bh as u32);
                    self.bar_drawn.borrow_mut().insert(rightwin, key.clone());
                }
            }

            // Draw the visualizer chrome using the shared command pipeline.
            // This must happen before draw_clock() so the text overlay and
            // finder/OSD layers composite correctly on top of it.
            // Skip center window placement when a popup (finder/clipboard/notification)
            // owns the center window — `resize_bar_win()` handles that placement
            // to avoid geometry conflicts that cause flickering.
            if mi == self.selmon
                && !self.finder.is_active()
                && !self.clipboard.is_active()
                && !self.notification.is_center_active()
            {
                let vizwin = m.barcenterwin;
                if let Some(center) = placement.center_bar {
                    let (dw, dh) = (center.w.max(1) as u32, bh.max(1) as u32);
                    self.place_cached(vizwin, center.x, center.y, center.w as i32, center.h as i32)?;
                    self.conn.flush()?;
                    self.drw.resize(dw, dh);
                    // Native GL primitive exception: the visualizer chrome
                    // is rendered via the X11 command pipeline. The clock
                    // text overlay may use GL for anti-aliased text, but that
                    // draws on top of this chrome in draw_clock_text().
                    if let Err(e) = self.drw.execute_commands(&self.metrics, &cmds.clock) {
                        eprintln!("rwm: visualizer commands: {e}");
                    }
                    if self.finder_argb_visual != 0 && !self.finder_argb_visual_ptr.is_null() {
                        self.drw.present_picture(
                            self.drw.picture(),
                            vizwin as x11::xlib::Window,
                            self.finder_argb_visual_ptr,
                            dw, dh,
                        );
                    } else {
                        self.drw.map(vizwin as x11::xlib::Window, dw, dh);
                    }
                    self.clock_drawn.borrow_mut().insert(vizwin, ClockDrawn {
                        x: center.x,
                        y: center.y,
                        w: center.w as i32,
                        text: String::new(),
                        edge_left: true,
                        edge_right: true,
                        roll: None,
                    });
                }
            }

            self.draw_clock(mi)?;
        }
        self.conn.flush()?;
        self.force_windows.borrow_mut().clear();
        Ok(())
    }

    /// One pass of the bar's per-tick work: applies state changes, then
    /// redraws the bars only when their contents or layout changed. Window
    /// motion and client configure events do not get here.
    pub fn refresh(&mut self) -> Result {
        // Held move/resize keys advance on this same 60 Hz wakeup, before the
        // fullscreen early return so they also work over a fullscreen client.
        self.tick_held_window_keys()?;
        // The capture worker runs off-connection; fold its result in before
        // taking the notice so a new copy appears in this frame.
        let clipboard_capture = self.clipboard.poll_capture(Instant::now());
        let clipboard_notice = self.clipboard.take_notice();
        // Claim ownership on the WM X connection immediately after capture.
        // This makes rwm the CLIPBOARD owner so the data survives source close.
        if self.clipboard.needs_claim() {
            if let Err(err) = self.clipboard.flush_claim(&self.conn) {
                eprintln!("rwm: clipboard: claim failed: {err}");
            }
        }
        // A transition forces bar_dirty above, so the frame that enters or
        // leaves fullscreen still runs the full path. Steady-state timed ticks
        // while fullscreen take the cheap path below.
        self.sync_bar_suspended();
        // The dock animates and repaints on its own schedule, before the bar's
        // fullscreen early return below.
        self.refresh_docks(Instant::now())?;
        let mut bars = std::mem::take(&mut self.bar_dirty) | clipboard_capture;
        let now = Instant::now();
        if self.tick_osd(now) {
            bars = true;
        }
        if self.bar_suspended && !bars && !self.finder.is_active() && !self.clipboard.is_active() {
            // Keep draining notification events with fullscreen=true so they
            // are filed in history instead of popping up when fullscreen ends.
            // MPRIS still has to be read here: a fullscreen video is exactly
            // when the dim guard must see playback, while the bar repaint it
            // may dirty stays deferred until fullscreen ends.
            let _ = self.update_mpris();
            let _ = self.notification.poll(true, self.bar_h(), now)?;
            return Ok(());
        }
        let finder_dirty = self.finder.tick()?;
        // OCR finishes on a worker thread while Finder is closed. When its
        // result opens the popup, install the modal grabs here just like a
        // Super+A press would.
        if self.finder.is_active() && !self.finder_grabbed {
            self.finder_open()?;
        }
        let finder_active = self.finder.is_active();
        // The strip's caret blink and delayed disk flush run on the bar tick.
        let clipboard_dirty = self.clipboard.tick(Instant::now());
        // A capture can land between the poll above and this tick; prefer the
        // newest notice so that copy is not held until the next refresh.
        let clipboard_notice = self.clipboard.take_notice().or(clipboard_notice);
        let clipboard_active = self.clipboard.is_active();
        // A popup can also open itself from an async worker. Whichever path
        // took the center window, the OSD must not keep fighting for it.
        if (finder_active || clipboard_active) && self.osd.is_some() {
            self.dismiss_osd();
            bars = true;
        }
        self.notification
            .set_finder_active(finder_active || clipboard_active);
        bars |= finder_dirty;
        bars |= clipboard_dirty;
        let notification_was_active = self.notification_center_active_last;
        let notification_had_focus = self.notification.has_input_focus();
        let fullscreen = self.monitor_fullscreen(self.selmon);
        if fullscreen != self.notification_fullscreen {
            if fullscreen {
                self.notification.clear_for_fullscreen(self.bar_h());
                bars = true;
            }
            self.notification_fullscreen = fullscreen;
        }
        if let Some(notice) = clipboard_notice {
            if !fullscreen && !finder_active && !clipboard_active {
                let clock_min = self.metrics.text_width(&self.clock) + 2 * CLOCKPAD;
                self.notification.show_clipboard(
                    notice.text,
                    notice.png.as_ref(),
                    clock_min,
                    self.bar_h(),
                );
                self.notification_force.set(true);
                bars = true;
            }
        }
        if self.notification.poll(fullscreen, self.bar_h(), now)? {
            bars = true;
        }
        self.sync_center_class()?;
        let notification_active = self.notification.is_center_active();
        let notification_has_focus = self.notification.has_input_focus();
        if !finder_active && !clipboard_active && notification_had_focus != notification_has_focus {
            if notification_has_focus {
                let win = self.monitors[self.selmon].barcenterwin;
                self.set_focus_window(win, InputFocus::PARENT)?;
            } else {
                // Hand the keyboard back to the selected client instead of
                // leaving focus on root while the border still names a client.
                self.focus()?;
            }
        }
        if notification_was_active && !notification_active && !finder_active && !clipboard_active {
            // A pointer event may have closed history before refresh ran, so
            // the cached clock frame is stale even though the manager now says
            // it is inactive. Force a real repaint, not just a geometry update.
            bars = true;
            for mi in 0..self.monitors.len() {
                self.stack_finder(mi, false)?;
                let win = self.monitors[mi].barcenterwin;
                self.geom_cache.borrow_mut().remove(&win);
                self.clock_drawn.borrow_mut().remove(&win);
                self.force_windows.borrow_mut().insert(win);
            }
            self.conn.flush()?;
        }
        if self.update_mpris() {
            bars = true;
        }
        if self.update_clock() {
            // The clock text can change the width budget, which moves and
            // resizes the other bar sections too.
            bars = true;
        }
        // dwm freezes the animated clock width while Finder or a notification
        // owns the center window, so its resize deadline never competes with
        // the popup frames. Still sample the level so it resumes in sync.
        // Freeze visualizer animation while OSD/notification/finder/clipboard owns
        // the center window (same policy as layout/growth), so the OSD bar doesn't
        // drift and we don't keep "playing" the meter behind it.
        let clock_level_changed = !self.bar_suspended
            && self.clock_animated(self.selmon)
            && self.update_clock_anim();
        let clock_text_anim = !self.bar_suspended && self.update_clock_text_roll();
        let clock_anim = !finder_active
            && !clipboard_active
            && !notification_active
            && (clock_level_changed || clock_text_anim);
        if self.update_status() {
            bars = true;
        }
        if self.update_mpris_scroll() {
            bars = true;
        }
        // Position changes are interpolated from the last D-Bus reading. Only
        // repaint when the progress bar would visibly move.
        let progress = self.mpris.current_progress();
        let progress_changed = match (progress, self.last_progress) {
            (Some(now), Some(before)) => (now - before).abs() >= PROGRESS_EPSILON,
            (None, None) => false,
            _ => true,
        };
        if progress_changed {
            self.last_progress = progress;
            bars = true;
        }
        if bars {
            self.update_bars_geometry()?;
            self.draw_bars()?;
            if finder_active {
                self.finder_draw()?;
                // Mapping the neighboring bar sections can put the center
                // window back below them. dwm's final raise in resizebarwin()
                // keeps the popup and its marker above every bar section.
                if self.finder.is_active() {
                    self.stack_finder(self.selmon, true)?;
                    self.conn.flush()?;
                }
            } else if clipboard_active {
                self.clipboard_draw()?;
                if self.clipboard.is_active() {
                    self.stack_finder(self.selmon, true)?;
                    self.conn.flush()?;
                }
            } else if notification_active {
                self.notification_draw()?;
                if self.notification.is_center_active() {
                    self.stack_finder(self.selmon, true)?;
                    self.conn.flush()?;
                }
            }
        } else if clock_anim {
            // Only the center window's width changed: redraw just the clocks.
            for mi in 0..self.monitors.len() {
                if self.monitors[mi].showbar {
                    self.draw_clock(mi)?;
                }
            }
            self.conn.flush()?;
        }
        self.notification_center_active_last = self.notification.is_center_active();
        Ok(())
    }

    fn rightbar_x(&self, mi: usize) -> i32 {
        let b = self.barwidths(mi);
        let gap = if self.tray_width(mi) > 0 { BARGAP } else { 0 };
        self.tray_x(mi) - gap - b.rw
    }

    fn update_mpris_marker_class(&self, mi: usize) -> Result {
        let class = if self.mpris_marker_hovered {
            b"dwm-mpris-volume-marker-larg\0".as_slice()
        } else {
            b"dwm-mpris-volume-marker\0".as_slice()
        };
        let mut wm_class = b"dwm-mpris-volume-marker\0".to_vec();
        wm_class.extend_from_slice(class);
        self.conn
            .change_property8(
                PropMode::REPLACE,
                self.monitors[mi].mpris_markerwin,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                &wm_class,
            )?
            .check()?;
        Ok(())
    }

    fn pointer_over_mpris_bar(&self, mi: usize, x: i32, y: i32) -> bool {
        let m = &self.monitors[mi];
        let h = self.bar_h()
            * if self.mpris_hovered && self.mpris.present && mi == self.selmon {
                2
            } else {
                1
            };
        x >= self.rightbar_x(mi)
            && x < self.rightbar_x(mi) + self.barwidths(mi).rw
            && y >= m.by
            && y < m.by + h
    }

    fn set_mpris_volume_from_x(&mut self, mi: usize, x: i32) {
        let slider_x = 46;
        let slider_w = (self.barwidths(mi).rw - slider_x - 120).max(1);
        let position = (x - slider_x - 12) as f32 / slider_w as f32;
        let volume = crate::mpris::slider_volume(position);
        self.mpris.volume = volume;
        self.mpris_volume_pending = Some((volume, Instant::now()));

        // Throttle actual sends during drag to avoid extension/player races.
        // (Small interval keeps YouTube responsive without flooding native messaging.)
        let should_send = match self.mpris_volume_last_sent_at {
            Some(last) => last.elapsed() >= Duration::from_millis(40),
            None => true,
        };
        if !should_send {
            return;
        }
        self.mpris_volume_last_sent_at = Some(Instant::now());
        if self.yt.present || crate::rwm_bridge::is_bridge_service(&self.mpris.service) {
            crate::rwm_bridge::send_set_volume(volume);
        } else {
            crate::mpris::set_volume(&self.mpris.service, volume);
        }
    }

    fn flush_pending_mpris_volume(&mut self) {
        let Some((volume, _sent_at)) = self.mpris_volume_pending else {
            return;
        };
        // Always send the final dragged value on release; drag updates are throttled.
        self.mpris.volume = volume;
        self.mpris_volume_last_sent_at = Some(Instant::now());
        if self.yt.present || crate::rwm_bridge::is_bridge_service(&self.mpris.service) {
            crate::rwm_bridge::send_set_volume(volume);
        } else {
            crate::mpris::set_volume(&self.mpris.service, volume);
        }
    }

    fn mpris_panel_button(&mut self, mi: usize, x: i32, y: i32, button: u8) {
        let bh = self.bar_h();
        // The expanded right-bar window is the source of the click event. Do
        // not also require the separately tracked hover flag here: resizing
        // the bar can generate a crossing event immediately before the click,
        // which otherwise makes valid panel clicks get discarded silently.
        if !self.mpris.present || y < bh || y >= bh * 2 {
            return;
        }
        if button == 4 || button == 5 {
            let delta = if button == 4 { 0.05 } else { -0.05 };
            self.mpris.volume = (self.mpris.volume + delta).clamp(0.0, 1.0);
            self.mpris_volume_pending = Some((self.mpris.volume, Instant::now()));
            self.mpris_volume_last_sent_at = Some(Instant::now());
            if self.yt.present || crate::rwm_bridge::is_bridge_service(&self.mpris.service) {
                crate::rwm_bridge::send_set_volume(self.mpris.volume);
            } else {
                crate::mpris::set_volume(&self.mpris.service, self.mpris.volume);
            }
            return;
        }
        if button != 1 {
            return;
        }

        let control_w = 34;
        let slider_x = control_w + 12;
        let slider_w = (self.barwidths(mi).rw - slider_x - 120).max(1);
        let volume_x = slider_x + slider_w + 6;
        let previous_x = volume_x + 46;
        let next_x = previous_x + control_w;
        let marker_half = if self.mpris_marker_hovered { 16 } else { 12 };
        if x < control_w {
            // Transport controls always target the actual native MPRIS
            // service. The browser bridge is only used for YouTube state and
            // volume, not for play/pause or track navigation.
            crate::mpris::play_pause(&self.mpris.service);
        } else if x >= slider_x - marker_half && x <= slider_x + slider_w + marker_half {
            self.mpris_volume_drag = true;
            self.mpris_volume_pending = None;
            self.set_mpris_volume_from_x(mi, x);
        } else if x >= previous_x && x < next_x {
            crate::mpris::previous(&self.mpris.service);
        } else if x >= next_x && x < next_x + control_w {
            crate::mpris::next(&self.mpris.service);
        }
    }

    fn mpris_transport_hit(&self, mi: usize, x: i32) -> bool {
        crate::ui::bar::mpris_transport_hit(self.barwidths(mi).rw, x)
    }

    /// A left click on a workspace cell switches to that workspace on the
    /// monitor whose strip was clicked. Cell geometry matches `Drw::tags`:
    /// the row starts at `BORDERPX` and each tag is `textw(TAG_LABEL)` wide.
    fn tags_button(&mut self, e: &ButtonPressEvent) -> Result<bool> {
        if e.detail != 1 {
            return Ok(false);
        }
        if !self.monitors.iter().any(|m| m.barwin == e.event) {
            return Ok(false);
        }
        let cell = self.metrics.textw(TAG_LABEL);
        let Some(tagbit) = crate::ui::bar::tag_at(e.event_x as i32, cell) else {
            return Ok(false);
        };
        // A click also selects the monitor under the pointer, so a strip on a
        // non-focused monitor switches that monitor's workspace.
        self.activate_monitor_at(e.root_x as i32, e.root_y as i32)?;
        self.view(tagbit)?;
        self.bar_dirty = true;
        Ok(true)
    }

    /// dwm's `notification_clock_hit`: only the fixed clock-sized part of the
    /// animated center window opens history while the clock is shown.
    fn notification_clock_hit(&self, mi: usize, x: i32) -> bool {
        if self.notification.is_center_active() {
            return true;
        }
        let cw = self.barwidths(mi).cw;
        // The fixed clock sits after the left padding; the right padding is
        // pure visualizer growth and must not open history on its own.
        let left = self.clock_left_extra(mi);
        self.notification.clock_hit(x, left, cw)
    }

    /// Applies the small state changes caused by pointer events. The next
    /// refresh does the geometry and pixel work, like dwm's drawbars/resize.
    fn notification_pointer_state(&mut self, dirty: bool) -> Result {
        if dirty {
            self.bar_dirty = true;
            self.sync_center_class()?;
        }
        Ok(())
    }

    fn notification_enter(&mut self, e: &EnterNotifyEvent) -> Result<bool> {
        let Some(mi) = self.monitors.iter().position(|m| m.barcenterwin == e.event) else {
            return Ok(false);
        };
        if mi != self.selmon {
            return Ok(false);
        }
        if self.finder.is_active() || self.clipboard.is_active() || self.monitor_fullscreen(mi) {
            return Ok(true);
        }
        if !self.notification_clock_hit(mi, e.event_x as i32) {
            return Ok(true);
        }
        let dirty = self.notification.enter(
            e.event_x as i32,
            e.event_y as i32,
            e.root_x as i32,
            e.root_y as i32,
            self.bar_h(),
        );
        self.notification_pointer_state(dirty)?;
        Ok(true)
    }

    fn notification_leave(&mut self, e: &LeaveNotifyEvent) -> Result<bool> {
        let Some(mi) = self.monitors.iter().position(|m| m.barcenterwin == e.event) else {
            return Ok(false);
        };
        if mi != self.selmon {
            return Ok(false);
        }
        if self.finder.is_active() || self.clipboard.is_active() {
            return Ok(true);
        }
        let dirty = self.notification.leave(self.bar_h());
        self.notification_pointer_state(dirty)?;
        Ok(true)
    }

    fn notification_motion(&mut self, e: &MotionNotifyEvent) -> Result<bool> {
        let Some(mi) = self.monitors.iter().position(|m| m.barcenterwin == e.event) else {
            return Ok(false);
        };
        if mi != self.selmon {
            return Ok(false);
        }
        if self.finder.is_active() || self.clipboard.is_active() || self.monitor_fullscreen(mi) {
            return Ok(true);
        }
        if !self.notification_clock_hit(mi, e.event_x as i32) {
            return Ok(true);
        }
        let dirty = self.notification.motion(
            e.event_x as i32,
            e.event_y as i32,
            e.root_x as i32,
            e.root_y as i32,
            self.bar_h(),
        );
        self.notification_pointer_state(dirty)?;
        Ok(true)
    }

    fn notification_button(&mut self, e: &ButtonPressEvent) -> Result<bool> {
        let Some(mi) = self.monitors.iter().position(|m| m.barcenterwin == e.event) else {
            return Ok(false);
        };
        if mi != self.selmon {
            return Ok(false);
        }
        if self.finder.is_active() || self.clipboard.is_active() || self.monitor_fullscreen(mi) {
            return Ok(true);
        }
        // Without an active popup, clicks on the clock remain ordinary root
        // bindings, exactly as in dwm's buttonpress().
        if !self.notification.is_center_active() {
            return Ok(false);
        }
        let had_focus = self.notification.has_input_focus();
        self.notification
            .button(e.detail, e.event_x as i32, e.event_y as i32, self.bar_h());
        let has_focus = self.notification.has_input_focus();
        if had_focus != has_focus {
            if has_focus {
                self.set_focus_window(self.monitors[mi].barcenterwin, InputFocus::PARENT)?;
            } else {
                self.focus()?;
            }
        }
        self.bar_dirty = true;
        self.sync_center_class()?;
        Ok(true)
    }

    /// Returns true when a notification input row or the open history consumed
    /// this key. Ordinary WM bindings must not run in that case.
    fn notification_keypress(&mut self, e: &KeyPressEvent) -> Result<bool> {
        let sym = self.event_keysym(e);
        let state = u16::from(e.state) & CLEAN_MASK;
        let had_focus = self.notification.has_input_focus();
        let consumed = if had_focus {
            let text = Finder::key_char(sym, state)
                .map(String::from)
                .unwrap_or_default();
            self.notification.keypress(sym, &text, self.bar_h())
        } else if self.notification.is_history_active() && sym == XK_Escape {
            self.notification.escape(self.bar_h())
        } else {
            false
        };
        if !consumed {
            return Ok(false);
        }
        let has_focus = self.notification.has_input_focus();
        if had_focus != has_focus {
            if has_focus {
                self.set_focus_window(self.monitors[self.selmon].barcenterwin, InputFocus::PARENT)?;
            } else {
                self.focus()?;
            }
        }
        self.bar_dirty = true;
        self.sync_center_class()?;
        Ok(true)
    }

    pub fn handle(&mut self, event: Event) -> Result {
        // Keep the SendEvent bit before the event is destructured. ICCCM
        // withdrawals arrive as synthetic UnmapNotify events, while rwm's own
        // unmap requests produce real ones that must still be counted.
        let sent_event = event.sent_event();
        // Selection traffic for the clipboard's hidden owner window must reach
        // the clipboard even while Finder or the strip is modal: a new copy can
        // arrive, and other clients can request the CLIPBOARD we own.
        match &event {
            Event::PropertyNotify(e) if self.clipboard.wants_property_notify(e) => {
                return self.clipboard.property_notify(&self.conn, e);
            }
            Event::SelectionRequest(e) if self.clipboard.is_selection(e.selection) => {
                return self.clipboard.selection_request(&self.conn, e);
            }
            Event::SelectionClear(e) if self.clipboard.is_selection(e.selection) => {
                self.clipboard.clear_ownership(e);
                return Ok(());
            }
            Event::XfixesSelectionNotify(e) if self.clipboard.is_selection(e.selection) => {
                let result = self.clipboard.selection_owner_changed(&self.conn, e);
                // The capture worker cannot wake poll(2); refresh soon so its
                // result is integrated and the notice popup appears at once.
                self.bar_dirty = true;
                return result;
            }
            _ => {}
        }
        // PiP's Escape grab is intentionally a no-op: do not let the key
        // reach the browser, where its default behavior closes the overlay.
        if let Event::KeyPress(e) = &event
            && self.event_keysym(e) == XK_Escape
            && self
                .client_index_of(e.event)
                .is_some_and(|idx| self.clients[idx].pip_wallpaper)
        {
            return Ok(());
        }
        // While the finder is modal it owns keyboard and button input before
        // any of the ordinary WM bindings, as in dwm's buttonpress/keypress.
        if self.finder.is_active() {
            match &event {
                Event::KeyPress(e) => {
                    let sym = self.event_keysym(&e);
                    self.finder.keypress(sym, u16::from(e.state) & CLEAN_MASK);
                    if !self.finder.is_active() {
                        // Escape and Return close Finder inside Finder itself.
                        self.finder_close()?;
                    } else {
                        self.bar_dirty = true;
                    }
                    return Ok(());
                }
                Event::ButtonPress(e) => {
                    let (rx, ry) = (e.root_x as i32, e.root_y as i32);
                    if !self.finder_pointer_inside(rx, ry) {
                        self.finder_close()?;
                        self.finder_focus_pointer(rx, ry)?;
                        return Ok(());
                    }
                    if let Some((_, popup_y, _, _)) = self.finder_place(self.selmon) {
                        self.finder
                            .buttonpress(e.detail, ry - popup_y, self.bar_h());
                    }
                    if !self.finder.is_active() {
                        // A click on a result launches and closes Finder there.
                        self.finder_close()?;
                    } else {
                        self.bar_dirty = true;
                    }
                    return Ok(());
                }
                Event::ButtonRelease(_) => return Ok(()),
                Event::MotionNotify(e) => {
                    let (rx, ry) = (e.root_x as i32, e.root_y as i32);
                    if self.finder_pointer_inside(rx, ry)
                        && let Some((_, popup_y, _, _)) = self.finder_place(self.selmon)
                    {
                        self.finder.motion(ry, popup_y, self.bar_h());
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        // The clipboard strip is modal while open: it owns keyboard and pointer
        // input before any ordinary WM bindings, exactly like Finder.
        if self.clipboard.is_active() {
            match &event {
                Event::KeyPress(e) => {
                    let sym = self.event_keysym(&e);
                    self.clipboard
                        .keypress(&self.conn, sym, u16::from(e.state) & CLEAN_MASK)?;
                    if !self.clipboard.is_active() {
                        // Escape, Return or Enter closed the strip inside itself.
                        self.clipboard_close()?;
                    } else {
                        self.bar_dirty = true;
                    }
                    return Ok(());
                }
                Event::ButtonPress(e) => {
                    let (rx, ry) = (e.root_x as i32, e.root_y as i32);
                    if !self.clipboard_pointer_inside(rx, ry) {
                        self.clipboard_close()?;
                        self.finder_focus_pointer(rx, ry)?;
                        return Ok(());
                    }
                    if let Some((px, py, _, _)) = self.clipboard_place(self.selmon) {
                        self.clipboard
                            .button_press(e.detail, u16::from(e.state), rx - px, ry - py);
                    }
                    if !self.clipboard.is_active() {
                        self.clipboard_close()?;
                    } else {
                        self.bar_dirty = true;
                    }
                    return Ok(());
                }
                Event::ButtonRelease(e) => {
                    let (rx, ry) = (e.root_x as i32, e.root_y as i32);
                    if let Some((px, py, _, _)) = self.clipboard_place(self.selmon) {
                        self.clipboard
                            .button_release(&self.conn, e.detail, rx - px, ry - py)?;
                    }
                    if !self.clipboard.is_active() {
                        // A click on a card took ownership and closed the strip.
                        self.clipboard_close()?;
                    } else {
                        self.bar_dirty = true;
                    }
                    return Ok(());
                }
                Event::MotionNotify(e) => {
                    let (rx, ry) = (e.root_x as i32, e.root_y as i32);
                    if let Some((px, py, _, _)) = self.clipboard_place(self.selmon) {
                        let (x, y) = (rx - px, ry - py);
                        self.clipboard.motion(x, y, u16::from(e.state));
                        self.set_clipboard_cursor(self.clipboard.draggable_at(x, y))?;
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        match event {
            // XI2 sees clicks on embedded icon windows without competing with
            // the app for the core ButtonPress selection.
            Event::XinputButtonPress(e) => {
                const FP1616_ONE: i32 = 1 << 16;
                let (x, y) = (e.root_x / FP1616_ONE, e.root_y / FP1616_ONE);
                if self.pointer_in_tray(x, y) {
                    let icon = self.tray.icon_at(
                        x - self.tray_x(self.selmon),
                        self.tray_icon_size(),
                        SYSTRAY_SPACING,
                    );
                    self.record_tray_click(icon.unwrap_or(0));
                }
                return Ok(());
            }
            // Override-redirect menus map without a MapRequest. This is the
            // only place to catch them before the next raise_bars() buries them.
            Event::MapNotify(e) if self.is_tray_menu(e.window) => {
                self.track_tray_menu(e.window)?;
                return Ok(());
            }
            // Ordinary applications map their right-click menus and tooltips
            // without a MapRequest. Track them too, so the next arrange() does
            // not leave them under a newly spawned tiled window.
            Event::MapNotify(e) if self.is_unmanaged_overlay(e.window) => {
                self.track_overlay(e.window)?;
                return Ok(());
            }
            Event::MapRequest(e) => {
                if self.is_tray_icon(e.window) {
                    self.tray.set_visible(e.window, true);
                    self.relayout_tray()?;
                    return Ok(());
                }
                let tray_menu = self.is_tray_menu(e.window);
                if tray_menu && !self.is_managed(e.window) {
                    let unmanaged = self
                        .conn
                        .get_window_attributes(e.window)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .is_some_and(|a| a.override_redirect || a.class == WindowClass::INPUT_ONLY);
                    if unmanaged || is_popup_win_type(self.read_win_type(e.window)) {
                        let _ = self.conn.map_window(e.window);
                        self.track_tray_menu(e.window)?;
                        return Ok(());
                    }
                    // A regular window the app opened from its tray icon is
                    // still managed like any other client. Remember it before
                    // arrange() raises the bar layer so it ends up on top.
                    self.track_tray_menu(e.window)?;
                }
                if !self.is_managed(e.window) {
                    // Do not manage override-redirect or InputOnly windows.
                    let attrs = self
                        .conn
                        .get_window_attributes(e.window)
                        .ok()
                        .and_then(|c| c.reply().ok());
                    if let Some(attrs) = attrs {
                        if attrs.override_redirect || attrs.class == WindowClass::INPUT_ONLY {
                            let _ = self.conn.map_window(e.window);
                            let _ = self.track_overlay(e.window);
                            // Mapping a root child puts it at the top of the
                            // stack, so restore the bar layer immediately.
                            let _ = self.raise_bars();
                            let _ = self.conn.flush();
                        } else if self.should_ignore_window(e.window) {
                            let _ = self.conn.map_window(e.window);
                            let _ = self.track_overlay(e.window);
                            // Mapping a root child puts it at the top of the
                            // stack, so restore the bar layer immediately.
                            let _ = self.raise_bars();
                            let _ = self.conn.flush();
                        } else {
                            self.manage(e.window)?;
                        }
                    }
                } else {
                    // A managed client mapping itself must not escape its
                    // workspace: let the layout decide whether it is visible.
                    // A blind map here would leave a hidden window on screen
                    // until the next arrange() unmaps it again. Clear the
                    // iconified flag first, though: a client restoring from the
                    // tray withdrew itself, so without this arrange() would
                    // unmap it again on the same pass.
                    //
                    // If the client is not iconified but its monitor is in
                    // fullscreen and it is not a fullscreen client, the layout
                    // unmapped it. A browser that detects the unmap (PiP in
                    // particular) and tries to remap would otherwise cause a
                    // map/unmap feedback loop with arrange().
                    let skip = self.client_index_of(e.window).is_some_and(|idx| {
                        !self.clients[idx].hidden
                            && !self.clients[idx].fullscreen
                            && !self
                                .fullscreen_windows(self.clients[idx].mon)
                                .is_empty()
                    });
                    if !skip {
                        self.set_hidden(e.window, false)?;
                        // apply_layout() sets the real map state when it maps the
                        // window; if the client belongs to another tag it stays
                        // unmapped and must not be counted as mapped here.
                        self.arrange()?;
                    }
                }
                self.bar_dirty = true;
            }
            // Tray icons hide by unmapping, so the row must shrink to close the
            // gap. Managed clients we unmapped ourselves (tag switch, iconify,
            // fullscreen) are marked by wm_unmap(); anything else is the client
            // withdrawing its own window, e.g. "close to tray" in Electron apps.
            // DestroyNotify is still what removes a client that went away.
            Event::UnmapNotify(e) => {
                // A popup that closes must leave the tracked layer; MapNotify
                // will add it again the next time the client opens it.
                self.popup_windows.borrow_mut().retain(|&w| w != e.window);
                self.overlay_windows.borrow_mut().retain(|&w| w != e.window);
                // Reparenting a mapped icon (scan_existing adopting an icon left
                // mapped by Discord or a previous WM) makes X do an internal
                // UnmapWindow before the reparent. That UnmapNotify is reported
                // via SubstructureNotify on the old parent, root, which we
                // select. It is our own reparent, not the app hiding the icon,
                // so ignore it or the freshly docked icon is immediately hidden.
                if self.is_tray_icon(e.window)
                    && e.event != self.root
                    && self.tray.set_visible(e.window, false)
                {
                    self.relayout_tray()?;
                }
                // A client-sent UnmapNotify is an ICCCM withdrawal. In
                // particular, a client may withdraw while rwm has already
                // unmapped it for another tag; X emits no event for that second
                // unmap, so this synthetic event is the only signal we get.
                // Do not run it through consume_client_unmap(): a real unmap of
                // ours can still be in flight and must keep its own marker.
                if sent_event && !e.from_configure && self.is_managed(e.window) {
                    self.client_withdraw(e.window)?;
                    self.bar_dirty = true;
                    return Ok(());
                }
                if !self.consume_client_unmap(e.window) {
                    return Ok(());
                }
                if self
                    .client_index_of(e.window)
                    .is_some_and(|idx| !self.clients[idx].hidden)
                {
                    // Without this the client stays "visible" in the tree: its
                    // tile is never released, and switching workspaces makes
                    // apply_layout() map the window again even though the
                    // client has stopped painting it, leaving an empty frame.
                    self.set_hidden(e.window, true)?;
                    self.arrange()?;
                    self.bar_dirty = true;
                }
            }
            Event::DestroyNotify(e) => {
                self.tray_menus.borrow_mut().retain(|&w| w != e.window);
                self.popup_windows.borrow_mut().retain(|&w| w != e.window);
                self.overlay_windows.borrow_mut().retain(|&w| w != e.window);
                if self.tray.undock(e.window) {
                    self.relayout_tray()?;
                } else {
                    self.unmanage(e.window)?;
                }
                self.bar_dirty = true;
            }
            Event::ConfigureNotify(e) if e.window == self.root => {
                self.updategeom()?;
            }
            Event::ConfigureNotify(e) if e.event == self.root && e.window != self.root => {
                // SubstructureNotify also reports stacking changes of other
                // override-redirect root children (menus, tooltips, OSDs).
                // They can raise themselves without asking the WM, so use the
                // notification to put the bar back on top. Our own windows and
                // clients are stacked by the layout paths above.
                // Managed clients are configured and restacked by the layout
                // paths above. In particular, PiP wallpaper is deliberately
                // restacked below ordinary clients; reacting to its own
                // ConfigureNotify by rebuilding the bar layer would restack
                // the dock trigger relative to PiP again and create a
                // ConfigureNotify feedback loop during fullscreen changes.
                // Only unmanaged root children can have raised themselves
                // without going through the WM's layout code.
                if !self.is_our_window(e.window) && !self.is_managed(e.window) {
                    self.raise_bars()?;
                    self.conn.flush()?;
                }
                return Ok(());
            }
            Event::MappingNotify(e) => {
                // A new layout (e.g. setxkbmap) changes both the keymap used for
                // grabs and the layout names shown in the bar.
                if e.request == x11rb::protocol::xproto::Mapping::KEYBOARD
                    || e.request == x11rb::protocol::xproto::Mapping::MODIFIER
                {
                    let _ = self.refresh_keysyms();
                    self.update_kb();
                    self.bar_dirty = true;
                }
            }
            Event::XkbStateNotify(e) => {
                // Switching the XKB group (Win+Space or another app's input
                // switcher) only changes state: no core MappingNotify is sent.
                // Modifier-only state changes arrive here too, so re-read the
                // layout only when a group component actually changed.
                let group_parts = u16::from(xkb::StatePart::GROUP_STATE)
                    | u16::from(xkb::StatePart::GROUP_BASE)
                    | u16::from(xkb::StatePart::GROUP_LATCH)
                    | u16::from(xkb::StatePart::GROUP_LOCK);
                if u16::from(e.changed) & group_parts != 0 {
                    self.update_kb();
                    self.bar_dirty = true;
                }
            }
            Event::XkbMapNotify(_) | Event::XkbNewKeyboardNotify(_) => {
                let _ = self.refresh_keysyms();
                self.update_kb();
                self.bar_dirty = true;
            }
            Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => {
                self.updategeom()?;
            }
            Event::ConfigureRequest(e) => {
                if self.is_tray_icon(e.window) {
                    // Icons do not choose their own cell; re-apply our geometry.
                    self.relayout_tray()?;
                    return Ok(());
                }
                if let Some((idx, mi, floating)) = self
                    .clients
                    .iter()
                    .enumerate()
                    .find_map(|(i, c)| (c.win == e.window).then_some((i, c.mon, c.floating)))
                {
                    if floating {
                        if self.clients[idx].pip_wallpaper {
                            // PiP-as-wallpaper owns the whole monitor. Ignore
                            // browser requests to move or resize it and
                            // reassert the WM-controlled geometry instead.
                            self.place_floating_inner(e.window, false)?;
                            return Ok(());
                        }
                        // C's configurerequest(): accept geometry changes for a
                        // floating client, then place only that client.
                        let geom = self.clients[idx].geom;
                        let mask = u16::from(e.value_mask);
                        let mut rect = Rect {
                            x: if mask & u16::from(ConfigWindow::X) != 0 {
                                e.x as i32
                            } else {
                                geom.x
                            },
                            y: if mask & u16::from(ConfigWindow::Y) != 0 {
                                e.y as i32
                            } else {
                                geom.y
                            },
                            w: if mask & u16::from(ConfigWindow::WIDTH) != 0 {
                                e.width as u32
                            } else {
                                geom.w
                            },
                            h: if mask & u16::from(ConfigWindow::HEIGHT) != 0 {
                                e.height as u32
                            } else {
                                geom.h
                            },
                        };
                        if self.clients[idx].win_type == WinType::PopupMenu {
                            // Popup menus are positioned by the app (context
                            // menus, tray popups). Accept the requested geometry
                            // without monitor clamping or recentering.
                            self.clients[idx].auto_place = false;
                        } else {
                            let m = self.monitors[mi].rect;
                            if rect.x >= m.x + m.w as i32 {
                                rect.x = m.x + m.w as i32 - rect.w as i32;
                            }
                            if rect.y >= m.y + m.h as i32 {
                                rect.y = m.y + m.h as i32 - rect.h as i32;
                            }
                            if rect.x + rect.w as i32 <= m.x {
                                rect.x = m.x;
                            }
                            if rect.y + rect.h as i32 <= m.y {
                                rect.y = m.y;
                            }
                            let pos_mask =
                                u16::from(ConfigWindow::X) | u16::from(ConfigWindow::Y);
                            let asked_position = mask & pos_mask != 0;
                            // Ignore the (0,0) default many toolkits send: they
                            // still expect the WM to center a fresh dialog.
                            let placeholder = asked_position
                                && e.x == 0
                                && e.y == 0
                                && !self.clients[idx].hints.user_position;
                            if asked_position && !placeholder {
                                // The client (or the user via a launcher) picked a
                                // position: stop auto-centering this window.
                                self.clients[idx].auto_place = false;
                            } else if self.clients[idx].auto_place {
                                // Size-only request: keep the dialog centered at
                                // its new size, or over its transient parent.
                                let (x, y) = self.auto_float_origin(
                                    &self.clients[idx],
                                    rect.w as i32,
                                    rect.h as i32,
                                );
                                rect.x = x;
                                rect.y = y;
                            }
                        }
                        self.clients[idx].geom = rect;
                        self.place_floating(e.window)?;
                    } else if let Some(rect) = self.geometry(mi, e.window) {
                        // A tiled client cannot resize itself. Tell it the
                        // geometry dwm chose instead of relaying the request.
                        let border = self
                            .clients
                            .iter()
                            .find(|c| c.win == e.window)
                            .map(client_border)
                            .unwrap_or(BORDERPX);
                        let inner_w = (rect.w as i32 - 2 * border).max(1) as u32;
                        let inner_h = (rect.h as i32 - 2 * border).max(1) as u32;
                        self.send_configure(e.window, rect, inner_w, inner_h, border as u32)?;
                        self.conn.flush()?;
                    }
                } else {
                    let mask = u16::from(e.value_mask);
                    let mut aux = ConfigureWindowAux::new();
                    if mask & u16::from(ConfigWindow::X) != 0 {
                        aux = aux.x(e.x as i32);
                    }
                    if mask & u16::from(ConfigWindow::Y) != 0 {
                        aux = aux.y(e.y as i32);
                    }
                    if mask & u16::from(ConfigWindow::WIDTH) != 0 {
                        aux = aux.width(e.width as u32);
                    }
                    if mask & u16::from(ConfigWindow::HEIGHT) != 0 {
                        aux = aux.height(e.height as u32);
                    }
                    if mask & u16::from(ConfigWindow::BORDER_WIDTH) != 0 {
                        aux = aux.border_width(e.border_width as u32);
                    }
                    if mask & u16::from(ConfigWindow::SIBLING) != 0 {
                        aux = aux.sibling(e.sibling);
                    }
                    let restacked = mask & u16::from(ConfigWindow::STACK_MODE) != 0;
                    if restacked {
                        aux = aux.stack_mode(e.stack_mode);
                    }
                    self.conn.configure_window(e.window, &aux)?;
                    if restacked {
                        // An unredirected window may have asked to be raised
                        // above everything, including the bar.
                        self.raise_bars()?;
                    }
                    self.conn.flush()?;
                }
            }
            Event::FocusIn(e) => {
                self.focus_in(&e)?;
            }
            Event::EnterNotify(e) => {
                if self.dock_enter(&e)? {
                    return Ok(());
                }
                // The Finder popup and its marker are separate override-redirect
                // windows. Crossing between them must not dirty the bars: that
                // made the final `stack_finder()` restack them on every crossing,
                // so the hover produced an endless enter/leave/flicker loop.
                let clipboard_crossing = self.clipboard.is_active()
                    && self.monitors.iter().any(|m| m.barcenterwin == e.event);
                let finder_crossing = (self.finder.is_active()
                    && self
                        .monitors
                        .iter()
                        .any(|m| m.barcenterwin == e.event || m.finder_markerwin == e.event))
                    || clipboard_crossing;
                if clipboard_crossing
                    && let Some((px, py, _, _)) = self.clipboard_place(self.selmon)
                {
                    let (x, y) = (e.root_x as i32 - px, e.root_y as i32 - py);
                    self.set_clipboard_cursor(self.clipboard.draggable_at(x, y))?;
                }
                if finder_crossing {
                    return Ok(());
                }
                // Moving the pointer to another monitor selects it and unfocuses
                // the previously focused monitor's window. This must run before
                // the focus-hold gate below: a crossing during that 120 ms window
                // is the only event this monitor change will ever produce, and
                // the pointer does not generate another one while it stays put.
                if !self.pointer_grabbed && !self.finder.is_active() && !self.clipboard.is_active()
                {
                    self.activate_monitor_at(e.root_x as i32, e.root_y as i32)?;
                }
                // A pointer grab keeps focus on the client being moved or
                // resized even when the pointer crosses a window stacked over
                // it. The same hold protects an explicit Alt+Tab focus from the
                // synthetic crossing generated by its pointer warp.
                if self.pointer_grabbed || Instant::now() < self.focus_hold_until {
                    return Ok(());
                }
                if self.notification_enter(&e)? {
                    return Ok(());
                }
                if let Some(mi) = self
                    .monitors
                    .iter()
                    .position(|m| m.barrightwin == e.event || m.mpris_markerwin == e.event)
                {
                    if mi == self.selmon && self.mpris.present {
                        if self.monitors[mi].mpris_markerwin == e.event {
                            if !self.mpris_marker_hovered {
                                self.mpris_marker_hovered = true;
                                self.bar_dirty = true;
                                self.update_mpris_marker_class(mi)?;
                            }
                        } else if !self.mpris_hovered {
                            // Drain queued snapshots first, then fetch the
                            // app's actual volume before expanding: a previous
                            // bar drag/scroll may have left a local optimistic
                            // value in the snapshot.
                            let _ = self.update_mpris();
                            if self.yt.present || crate::rwm_bridge::is_bridge_service(&self.mpris.service) {
                                // Use the volume reported by YouTube (bridge).
                                if self.yt.present {
                                    self.mpris.volume = self.yt.volume;
                                }
                            } else if let Some(volume) = crate::mpris::volume_now(&self.mpris.service) {
                                self.mpris.volume = volume;
                            }
                            self.mpris_hovered = true;
                            self.bar_dirty = true;
                            self.resize_bar_win(mi)?;
                        }
                    }
                    return Ok(());
                }
                // While Finder or the clipboard strip is modal, a pointer
                // crossing must not change the selected client or focus it. The
                // popup keeps keyboard focus until it closes and restores the
                // saved window.
                if self.finder.is_active() || self.clipboard.is_active() {
                    return Ok(());
                }
                let found = self
                    .clients
                    .iter()
                    .find(|c| {
                        c.win == e.event && !c.pip_wallpaper && self.is_visible(c)
                    })
                    .map(|c| (c.win, c.mon));
                if let Some((win, mon)) = found {
                    if self.keep_selection_entering_fullscreen(win, mon) {
                        return Ok(());
                    }
                    // Entering a window that is already selected changes nothing.
                    // Re-running focus() here would rewrite every client's border,
                    // the input focus and _NET_ACTIVE_WINDOW on each subwindow
                    // crossing, which keeps the CPU busy while the pointer moves.
                    let selection_changed =
                        self.selmon != mon || self.monitors[mon].sel != Some(win);
                    if selection_changed {
                        self.selmon = mon;
                        self.monitors[mon].sel = Some(win);
                        self.focus()?;
                        self.bar_dirty = true;
                        self.dock_dirty = true;
                    }
                }
            }
            Event::LeaveNotify(e) => {
                if self.dock_leave(&e)? {
                    return Ok(());
                }
                let finder_crossing = (self.finder.is_active()
                    && self
                        .monitors
                        .iter()
                        .any(|m| m.barcenterwin == e.event || m.finder_markerwin == e.event))
                    || (self.clipboard.is_active()
                        && self.monitors.iter().any(|m| m.barcenterwin == e.event));
                if finder_crossing {
                    return Ok(());
                }
                if self.notification_leave(&e)? {
                    return Ok(());
                }
                if let Some(mi) = self
                    .monitors
                    .iter()
                    .position(|m| m.barrightwin == e.event || m.mpris_markerwin == e.event)
                {
                    let root_x = e.root_x as i32;
                    let root_y = e.root_y as i32;
                    let mut dirty = false;
                    if self.monitors[mi].mpris_markerwin == e.event && self.mpris_marker_hovered {
                        self.mpris_marker_hovered = false;
                        dirty = true;
                        self.update_mpris_marker_class(mi)?;
                    }
                    let over_marker = self.mpris_marker_rect.is_some_and(|(x, y, w, h)| {
                        root_x >= x && root_x < x + w && root_y >= y && root_y < y + h
                    });
                    if !self.pointer_over_mpris_bar(mi, root_x, root_y)
                        && !over_marker
                        && !self.mpris_volume_drag
                        && (self.mpris_hovered || self.mpris_marker_hovered)
                    {
                        self.mpris_hovered = false;
                        self.mpris_marker_hovered = false;
                        dirty = true;
                        self.resize_bar_win(mi)?;
                    }
                    if dirty {
                        self.bar_dirty = true;
                    }
                    return Ok(());
                }
            }
            Event::ButtonPress(e) => {
                if self.dock_button(&e)? {
                    return Ok(());
                }
                if self.notification_button(&e)? {
                    return Ok(());
                }
                if self.tags_button(&e)? {
                    return Ok(());
                }
                self.bar_dirty = true;
                let state = u16::from(e.state) & CLEAN_MASK;
                let at = (e.root_x as i32, e.root_y as i32);
                let owner = self.clients.iter().find_map(|c| {
                    if c.win == e.event {
                        return Some((c.win, None));
                    }
                    let zone = c.edge_wins.iter().position(|w| *w == e.event)?;
                    Some((c.win, Some(tree::ZONE_EDGES[zone])))
                });
                if let Some((win, zone)) = owner {
                    if self
                        .client_index_of(win)
                        .is_some_and(|idx| self.clients[idx].pip_wallpaper)
                    {
                        // PiP is fixed wallpaper: clicks, including double
                        // clicks, must never enter the floating/tiled paths.
                        return Ok(());
                    }
                    match (state, e.detail, zone) {
                        (0, 1, Some(edges)) => return self.resizemouse(win, at, Some(edges)),
                        (MOD_4, 1, _) => return self.movemouse(win, at),
                        (MOD_4, 3, _) => return self.resizemouse(win, at, None),
                        _ => {}
                    }
                }
                if let Some(mi) = self
                    .monitors
                    .iter()
                    .position(|m| m.barrightwin == e.event || m.mpris_markerwin == e.event)
                {
                    if self.monitors[mi].mpris_markerwin == e.event {
                        self.mpris_marker_hovered = false;
                        let x = e.root_x as i32 - self.rightbar_x(mi);
                        let y = e.root_y as i32 - self.monitors[mi].by;
                        self.mpris_panel_button(mi, x, y, e.detail);
                        return Ok(());
                    }
                    // Transport buttons remain clickable even when a crossing
                    // event cleared the hover flag during bar resizing. Also
                    // accept clicks in the expanded panel's bottom row, which
                    // is only reachable when the panel window is already tall.
                    let bh = self.bar_h();
                    if self.mpris_hovered
                        || e.event_y as i32 >= bh
                        || self.mpris_transport_hit(mi, e.event_x as i32)
                    {
                        self.mpris_panel_button(mi, e.event_x as i32, e.event_y as i32, e.detail);
                        return Ok(());
                    }
                }
            }
            Event::ButtonRelease(e) => {
                // Fires a click when released over the icon it was pressed on,
                // and animates any held icon back to normal otherwise.
                if self.dock_release(&e)? {
                    return Ok(());
                }
                self.bar_dirty = true;
                if self
                    .monitors
                    .iter()
                    .any(|m| m.barrightwin == e.event || m.mpris_markerwin == e.event)
                {
                    if self.mpris_volume_drag {
                        self.mpris_volume_drag = false;
                        // Send final dragged value (drag sends are throttled).
                        self.flush_pending_mpris_volume();
                    }
                    // Keep pending volume briefly; update_mpris() will clear it once
                    // bridge/native state catches up, preventing jump-back on release.
                    self.bar_dirty = true;
                    return Ok(());
                }
            }
            Event::MotionNotify(e) => {
                if self.dock_motion(&e)? {
                    return Ok(());
                }
                if self.notification_motion(&e)? {
                    return Ok(());
                }
                if self.mpris_volume_drag {
                    if let Some(mi) = self
                        .monitors
                        .iter()
                        .position(|m| m.barrightwin == e.event || m.mpris_markerwin == e.event)
                    {
                        let x = e.root_x as i32 - self.rightbar_x(mi);
                        self.set_mpris_volume_from_x(mi, x);
                        self.bar_dirty = true;
                    }
                } else {
                    self.activate_monitor_at(e.root_x as i32, e.root_y as i32)?;
                }
            }
            Event::KeyPress(e) => {
                if self.notification_keypress(&e)? {
                    return Ok(());
                }
                self.key_press(e)?;
                self.bar_dirty = true;
            }
            Event::PropertyNotify(e)
                if e.atom == self.atoms.xembed_info && self.is_tray_icon(e.window) =>
            {
                if self.tray.read_info(&self.conn, e.window) {
                    self.relayout_tray()?;
                }
            }
            Event::PropertyNotify(e)
                if e.atom == self.atoms.net_wm_strut
                    || e.atom == self.atoms.net_wm_strut_partial =>
            {
                let win = e.window;
                let strut = self.read_strut(win);
                if let Some(idx) = self.client_index_of(win) {
                    if self.clients[idx].strut != strut {
                        self.clients[idx].strut = strut;
                        self.arrange()?;
                    }
                }
            }
            Event::PropertyNotify(e) if e.atom == self.atoms.net_wm_icon => {
                // A client changed its app icon; drop the decoded pixels so the
                // next bar frame reads the new property (AnDWM's `updateicon`).
                self.icon_cache.borrow_mut().remove(&e.window);
                self.dock_icon_cache.borrow_mut().remove(&e.window);
                self.dock_dirty = true;
                self.bar_dirty = true;
            }
            Event::PropertyNotify(e) if e.atom == u32::from(AtomEnum::WM_CLASS) => {
                if let Some(idx) = self.client_index_of(e.window) {
                    let class = self.read_wm_class(e.window);
                    if self.clients[idx].wm_class != class {
                        self.clients[idx].wm_class = class;
                        self.dock_dirty = true;
                    }
                }
            }
            Event::PropertyNotify(e)
                if e.atom == u32::from(AtomEnum::WM_NAME) || e.atom == self.atoms.net_wm_name =>
            {
                if e.window == self.root {
                    let prop = self
                        .conn
                        .get_property(false, self.root, e.atom, AtomEnum::ANY, 0, 1024)
                        .ok()
                        .and_then(|c| c.reply().ok());
                    if let Some(r) = prop {
                        let text = String::from_utf8_lossy(&r.value).into_owned();
                        let text = text.trim();
                        if !text.is_empty() {
                            self.status.set_custom(Some(text.to_string()));
                        } else {
                            self.status.set_custom(None);
                        }
                        self.update_status();
                    }
                } else {
                    // A client renamed itself; drop the cached title and let
                    // the next frame show the new name.
                    self.name_cache.borrow_mut().remove(&e.window);
                }
                self.bar_dirty = true;
            }
            Event::PropertyNotify(e) if e.atom == u32::from(AtomEnum::WM_NORMAL_HINTS) => {
                if let Some(idx) = self.client_index_of(e.window) {
                    let hints = self.read_size_hints(e.window).unwrap_or_default();
                    let (mon, transient, win_type, is_modal, auto_place, fullscreen, old_hints) = {
                        let c = &self.clients[idx];
                        (
                            c.mon,
                            c.transient_for,
                            c.win_type,
                            c.is_modal,
                            c.auto_place,
                            c.fullscreen,
                            c.hints,
                        )
                    };
                    let work = self.work(mon);
                    let old_float = wants_floating(win_type, transient, is_modal, &old_hints)
                        && !requests_fullscreen_size(&old_hints, work.w as i32, work.h as i32);
                    let new_float = wants_floating(win_type, transient, is_modal, &hints)
                        && !requests_fullscreen_size(&hints, work.w as i32, work.h as i32);
                    self.clients[idx].hints = hints;
                    // A client may publish its fixed size only after mapping;
                    // move it out of (or back into) the tiling tree then. A
                    // hint refresh that leaves the policy unchanged must not
                    // re-evaluate it at all (that used to undo Super+W).
                    let changed = if fullscreen || old_float == new_float {
                        false
                    } else {
                        self.set_client_floating(idx, new_float)
                    };
                    // Toolkits often publish size hints after mapping. Resize
                    // and re-center a still auto-placed floating window around
                    // them, including one that just became floating here.
                    if self.clients[idx].floating
                        && auto_place
                        && self.is_visible(&self.clients[idx])
                    {
                        let parent = self.transient_geometry(transient, mon);
                        self.clients[idx].geom =
                            floating_geometry(&hints, self.work(mon), parent, BORDERPX);
                        self.place_floating(e.window)?;
                    }
                    if changed {
                        self.arrange()?;
                    }
                }
            }
            Event::PropertyNotify(e) if e.atom == u32::from(AtomEnum::WM_HINTS) => {
                if let Some(idx) = self.client_index_of(e.window) {
                    let (wants_input, urgent) = self.read_wm_hints(e.window);
                    self.clients[idx].wants_input = wants_input;
                    self.clients[idx].urgent = urgent;
                    self.clients[idx].demands_attention = urgent;
                    if urgent {
                        let _ = self.sync_client_wm_state(&self.clients[idx]);
                    }
                    self.bar_dirty = true;
                }
            }
            Event::PropertyNotify(e)
                if e.atom == self.atoms.wm_transient_for
                    || e.atom == self.atoms.net_wm_window_type
                    || e.atom == self.atoms.net_wm_state =>
            {
                if let Some(idx) = self.client_index_of(e.window) {
                    if self.clients[idx].pip_wallpaper {
                        // PiP is WM-owned wallpaper. Browsers may rewrite
                        // _NET_WM_STATE while handling a double click (for
                        // example ABOVE or MAXIMIZED); never let that change
                        // its fixed stacking or floating policy. Do not
                        // rewrite an already-correct property: X11 emits a
                        // PropertyNotify for our own write too, so an
                        // unconditional sync here creates a busy feedback
                        // loop between rwm and Xorg.
                        //
                        // _NET_WM_STATE_HIDDEN is legitimate when rwm keeps
                        // PiP unmapped (fullscreen, tag switch). Allow it;
                        // only flag foreign atoms that would change PiP's
                        // fixed wallpaper role.
                        let state = self.read_net_wm_state(e.window);
                        let required = [
                            self.atoms.net_wm_state_below,
                            self.atoms.net_wm_state_sticky,
                            self.atoms.net_wm_state_skip_taskbar,
                            self.atoms.net_wm_state_skip_pager,
                        ];
                        let forbidden = [
                            self.atoms.net_wm_state_fullscreen,
                            self.atoms.net_wm_state_above,
                            self.atoms.net_wm_state_maximized_horz,
                            self.atoms.net_wm_state_maximized_vert,
                            self.atoms.net_wm_state_modal,
                            self.atoms.net_wm_state_demands_attention,
                        ];
                        let has_all_required = required.iter().all(|&a| state.contains(&a));
                        let has_forbidden = forbidden.iter().any(|&a| state.contains(&a));
                        let state_is_clean = has_all_required && !has_forbidden;
                        if !state_is_clean {
                            self.clients[idx].above = false;
                            self.clients[idx].below = true;
                            self.clients[idx].fullscreen = false;
                            self.clients[idx].maximized_horz = false;
                            self.clients[idx].maximized_vert = false;
                            self.clients[idx].is_modal = false;
                            let _ = self.sync_client_wm_state(&self.clients[idx]);
                            self.arrange()?;
                        }
                        return Ok(());
                    }
                    let win = e.window;
                    // Honor fullscreen requested by writing _NET_WM_STATE
                    // directly, without a _NET_WM_STATE ClientMessage.
                    let state = self.read_net_wm_state(win);
                    let wants_fullscreen = state.contains(&self.atoms.net_wm_state_fullscreen);
                    if wants_fullscreen != self.clients[idx].fullscreen {
                        self.toggle_fullscreen_for(win)?;
                    }
                    // Honor maximized states written to the property directly
                    // too. Dual maximize (HORZ + VERT) lifts the window into
                    // true fullscreen via apply_maximize_request.
                    for (atom, wants) in [
                        (
                            self.atoms.net_wm_state_maximized_horz,
                            state.contains(&self.atoms.net_wm_state_maximized_horz),
                        ),
                        (
                            self.atoms.net_wm_state_maximized_vert,
                            state.contains(&self.atoms.net_wm_state_maximized_vert),
                        ),
                    ] {
                        let cur = if atom == self.atoms.net_wm_state_maximized_horz {
                            self.clients[idx].maximized_horz
                        } else {
                            self.clients[idx].maximized_vert
                        };
                        if wants != cur {
                            self.apply_maximize_request(win, atom, if wants { 1 } else { 0 })?;
                        }
                    }
                    let transient_for = self.read_transient_for(win);
                    let win_type = self.read_win_type(win);
                    let is_modal = self.read_net_wm_state_modal(win);
                    let (mon, old_transient, was_modal, fullscreen) = {
                        let c = &self.clients[idx];
                        (c.mon, c.transient_for, c.is_modal, c.fullscreen)
                    };
                    self.clients[idx].transient_for = transient_for;
                    self.clients[idx].win_type = win_type;
                    self.clients[idx].is_modal = is_modal;
                    let work = self.work(mon);
                    let fs_sized = requests_fullscreen_size(
                        &self.clients[idx].hints,
                        work.w as i32,
                        work.h as i32,
                    ) && !wants_fullscreen;
                    let want_float =
                        (wants_floating(win_type, transient_for, is_modal, &self.clients[idx].hints)
                            && !fs_sized)
                            || matches!(win_type, WinType::Dock | WinType::Desktop);
                    // rwm writes HIDDEN (and the other WM-owned state atoms)
                    // itself whenever a tag switch maps or unmaps a client.
                    // That generates a PropertyNotify back to us; treating it
                    // as a new float decision would undo a manual float just
                    // because the window left its workspace. Of all the
                    // _NET_WM_STATE atoms, only MODAL affects floating, so
                    // recheck the policy only when it really changed (or when
                    // the type/transient property itself changed).
                    let recheck = e.atom != self.atoms.net_wm_state || is_modal != was_modal;
                    // Leave the saved layout state of a fullscreen client alone.
                    let changed = if fullscreen || !recheck {
                        false
                    } else {
                        self.set_client_floating(idx, want_float)
                    };
                    // pkexec-style dialogs often set _NET_WM_WINDOW_TYPE after
                    // mapping. Give those windows a real floating placement
                    // instead of freezing their temporary tiling tile.
                    let reposition = want_float
                        && self.clients[idx].auto_place
                        && (changed || transient_for != old_transient);
                    if reposition {
                        let parent = self.transient_geometry(transient_for, mon);
                        self.clients[idx].geom = floating_geometry(
                            &self.clients[idx].hints,
                            self.work(mon),
                            parent,
                            BORDERPX,
                        );
                        self.place_floating(win)?;
                    }
                    if changed || reposition {
                        self.arrange()?;
                    } else {
                        self.bar_dirty = true;
                    }
                }
            }
            Event::ClientMessage(e) => {
                self.client_message(e)?;
            }
            Event::SelectionRequest(e) => {
                self.tray.selection_request(&self.conn, &e)?;
                self.conn.flush()?;
            }
            Event::SelectionClear(e) if e.selection == self.tray.selection => {
                // Another tray took over. Hide our icons so their windows are
                // not stranded as visible children of an inert tray.
                self.tray.release(&self.conn);
                self.bar_dirty = true;
            }
            Event::Expose(e) => {
                // Like dwm's expose(), only the last event in a batch needs a
                // repaint, and only the window that was actually exposed. A
                // global force here makes every GL section swap during a drag.
                if e.count == 0
                    && self.monitors.iter().any(|m| {
                        [
                            m.barwin,
                            m.bartitlewin,
                            m.barkbwin,
                            m.barcenterwin,
                            m.barclockwin,
                            m.barrightwin,
                        ]
                        .contains(&e.window)
                    })
                {
                    self.force_windows.borrow_mut().insert(e.window);
                    if self.notification.is_center_active()
                        && self.monitors[self.selmon].barcenterwin == e.window
                    {
                        self.notification_force.set(true);
                    }
                    self.bar_dirty = true;
                }
                // A dock window can lose its rendered pixels when X maps or
                // resizes it. An expose is the reliable signal to repaint, so
                // icons do not stay invisible until the next hover animation.
                if e.count == 0 {
                    if let Some(mi) = self.monitors.iter().position(|m| {
                        m.dock.bg == e.window || m.dock.icons == e.window
                    }) {
                        self.monitors[mi].dock.dirty = true;
                        self.dock_dirty = true;
                        self.force_windows.borrow_mut().insert(e.window);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn client_message(&mut self, e: ClientMessageEvent) -> Result {
        if e.type_ == self.atoms.net_system_tray_opcode {
            // Freedesktop sends the message to the selection owner, with the
            // icon window both in `window` and in data.l[1]. Accept either
            // convention so different toolkits can dock.
            let data = e.data.as_data32();
            let icon = data
                .get(2)
                .copied()
                .or_else(|| data.get(1).copied())
                .unwrap_or(0);
            if e.window == self.tray.window
                || icon == e.window
                || data.get(1).copied().unwrap_or(0) == e.window
            {
                if self.tray.opcode(&self.conn, self.tray.window, &data)? {
                    // A newly docked icon must be placed and mapped now; apps
                    // do not necessarily follow the dock request with a map.
                    self.relayout_tray()?;
                    self.conn.flush()?;
                }
                return Ok(());
            }
        }
        if self.tray.is_xembed_message(&e) {
            self.tray.handle_xembed(&self.conn, &e)?;
            self.conn.flush()?;
            return Ok(());
        }
        if e.type_ == self.atoms.net_active_window {
            let win = e.window;
            if let Some(ci) = self.client_index_of(win) {
                let mon = self.clients[ci].mon;
                self.selmon = mon;
                self.monitors[mon].sel = Some(win);
                self.focus()?;
                self.focus_hold_until = Instant::now() + Duration::from_millis(120);
                self.bar_dirty = true;
            }
        } else if e.type_ == self.atoms.net_close_window {
            let win = e.window;
            if self.is_managed(win) {
                if self.supports_delete(win) {
                    let ev = ClientMessageEvent::new(
                        32,
                        win,
                        self.atoms.wm_protocols,
                        [self.atoms.wm_delete, CURRENT_TIME, 0, 0, 0],
                    );
                    self.conn.send_event(false, win, EventMask::NO_EVENT, ev)?;
                } else {
                    self.conn.kill_client(win)?;
                }
                self.conn.flush()?;
            }
        } else if e.type_ == self.atoms.net_current_desktop {
            let idx = e.data.as_data32()[0] as usize;
            if idx < TAG_COUNT as usize {
                let tag = 1u32 << idx;
                self.view(tag)?;
            }
        } else if e.type_ == self.atoms.net_wm_desktop {
            // A client is not allowed to decide which workspace the user
            // wants it on. Firefox-based browsers (and other apps with
            // session restore) replay the desktop their last window was on
            // as soon as a new window is mapped, which yanks the new window
            // off the workspace it was spawned on. EWMH explicitly lets a
            // WM treat application requests differently from direct user
            // actions: only honor a move when a pager asks for it (source
            // indication 2). Source 0/1 is an application or an old client.
            if e.data.as_data32()[1] != 2 {
                return Ok(());
            }
            let desk = e.data.as_data32()[0];
            if desk == 0xFFFFFFFF {
                // sticky: mark as all tags (best effort) - not fully modeled; skip
            } else {
                let idx = desk as usize;
                if idx < TAG_COUNT as usize {
                    let tag = 1u32 << idx;
                    if let Some(ci) = self.client_index_of(e.window) {
                        self.clients[ci].tags = tag;
                        let _ = self.set_client_desktop(self.clients[ci].win, tag);
                        self.arrange()?;
                    }
                }
            }
        } else if e.type_ == self.atoms.net_wm_state {
            let data = e.data.as_data32();
            let action = data[0];
            let atom1 = data[1];
            let atom2 = data[2];
            let win = e.window;
            if self.is_managed(win) {
                if self
                    .client_index_of(win)
                    .is_some_and(|idx| self.clients[idx].pip_wallpaper)
                {
                    // Do not honor browser attempts to make wallpaper PiP
                    // ABOVE, fullscreen, maximized, or otherwise tiled.
                    if let Some(idx) = self.client_index_of(win) {
                        let state = self.read_net_wm_state(win);
                        let required = [
                            self.atoms.net_wm_state_below,
                            self.atoms.net_wm_state_sticky,
                            self.atoms.net_wm_state_skip_taskbar,
                            self.atoms.net_wm_state_skip_pager,
                        ];
                        let forbidden = [
                            self.atoms.net_wm_state_fullscreen,
                            self.atoms.net_wm_state_above,
                            self.atoms.net_wm_state_maximized_horz,
                            self.atoms.net_wm_state_maximized_vert,
                            self.atoms.net_wm_state_modal,
                            self.atoms.net_wm_state_demands_attention,
                        ];
                        let has_all_required = required.iter().all(|&a| state.contains(&a));
                        let has_forbidden = forbidden.iter().any(|&a| state.contains(&a));
                        let state_is_clean = has_all_required && !has_forbidden;
                        if !state_is_clean {
                            self.clients[idx].above = false;
                            self.clients[idx].below = true;
                            self.clients[idx].fullscreen = false;
                            self.clients[idx].maximized_horz = false;
                            self.clients[idx].maximized_vert = false;
                            self.clients[idx].is_modal = false;
                            let _ = self.sync_client_wm_state(&self.clients[idx]);
                            self.arrange()?;
                        }
                    }
                    return Ok(());
                }
                let mut changed = false;
                for atom in [atom1, atom2] {
                    if atom == 0 {
                        continue;
                    }
                    if let Some(idx) = self.client_index_of(win) {
                        if atom == self.atoms.net_wm_state_fullscreen {
                            let is_fs = self.clients[idx].fullscreen;
                            let want = match action {
                                0 => false,
                                1 => true,
                                2 => !is_fs,
                                _ => is_fs,
                            };
                            if want != is_fs {
                                self.toggle_fullscreen_for(win)?;
                                changed = true;
                            }
                        } else if atom == self.atoms.net_wm_state_maximized_horz
                            || atom == self.atoms.net_wm_state_maximized_vert
                        {
                            self.apply_maximize_request(win, atom, action)?;
                            changed = true;
                        } else {
                            let cur = if atom == self.atoms.net_wm_state_above {
                                self.clients[idx].above
                            } else if atom == self.atoms.net_wm_state_below {
                                self.clients[idx].below
                            } else if atom == self.atoms.net_wm_state_modal {
                                self.clients[idx].is_modal
                            } else if atom == self.atoms.net_wm_state_demands_attention {
                                self.clients[idx].demands_attention
                            } else if atom == self.atoms.net_wm_state_hidden {
                                self.clients[idx].hidden
                            } else if atom == self.atoms.net_wm_state_sticky {
                                self.clients[idx].sticky
                            } else if atom == self.atoms.net_wm_state_skip_taskbar {
                                self.clients[idx].skip_taskbar
                            } else if atom == self.atoms.net_wm_state_skip_pager {
                                self.clients[idx].skip_pager
                            } else {
                                false
                            };
                            let want = match action {
                                0 => false,
                                1 => true,
                                2 => !cur,
                                _ => cur,
                            };
                            if atom == self.atoms.net_wm_state_above {
                                self.clients[idx].above = want;
                            } else if atom == self.atoms.net_wm_state_below {
                                self.clients[idx].below = want;
                            } else if atom == self.atoms.net_wm_state_modal {
                                self.clients[idx].is_modal = want;
                            } else if atom == self.atoms.net_wm_state_demands_attention {
                                self.clients[idx].demands_attention = want;
                            } else if atom == self.atoms.net_wm_state_hidden {
                                // Use the same path as Super+H/Shift+H so the
                                // restore stack and ICCCM state stay in sync.
                                if want {
                                    self.set_hidden(win, true)?;
                                } else {
                                    self.restore_client(win)?;
                                }
                            } else if atom == self.atoms.net_wm_state_sticky {
                                self.clients[idx].sticky = want;
                            } else if atom == self.atoms.net_wm_state_skip_taskbar {
                                self.clients[idx].skip_taskbar = want;
                            } else if atom == self.atoms.net_wm_state_skip_pager {
                                self.clients[idx].skip_pager = want;
                            }
                            if let Some(c) = self.clients.get(idx) {
                                let _ = self.sync_client_wm_state(c);
                            }
                            changed = true;
                        }
                    }
                }
                if changed {
                    self.arrange()?;
                }
            }
        } else if e.type_ == self.atoms.wm_change_state {
            // ICCCM WM_CHANGE_STATE
            let state = e.data.as_data32()[0];
            if state == WM_STATE_ICONIC {
                self.set_hidden(e.window, true)?;
                self.arrange()?;
            } else if state == WM_STATE_NORMAL {
                self.restore_client(e.window)?;
            } else if state == WM_STATE_WITHDRAWN {
                // WithdrawnState: the client gives up being shown. Hide it like
                // an iconified window so its tile collapses and a later tag
                // switch does not remap an empty, withdrawn window.
                self.set_hidden(e.window, true)?;
                self.arrange()?;
            }
        } else if e.type_ == self.atoms.net_wm_ping {
            // Reply to ping
            let mut ev = e;
            ev.response_type = x11rb::protocol::xproto::CLIENT_MESSAGE_EVENT;
            let _ = self.conn.send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                ev,
            );
            self.conn.flush()?;
        }
        Ok(())
    }

    fn apply_maximize_request(&mut self, win: Window, atom: u32, action: u32) -> Result {
        let Some(idx) = self.client_index_of(win) else {
            return Ok(());
        };
        let mi = self.clients[idx].mon;
        let is_horz = atom == self.atoms.net_wm_state_maximized_horz;
        let cur = if is_horz {
            self.clients[idx].maximized_horz
        } else {
            self.clients[idx].maximized_vert
        };
        let want = match action {
            0 => false,
            1 => true,
            2 => !cur,
            _ => cur,
        };
        if want == cur {
            return Ok(());
        }
        // Save the pre-maximize geometry before any resizing so a later
        // dual-maximize -> fullscreen exit can restore the original geometry.
        if self.clients[idx].saved_geom.is_none() && !self.clients[idx].fullscreen {
            self.clients[idx].saved_geom = Some(self.clients[idx].geom);
            self.clients[idx].saved_floating = self.clients[idx].floating;
        }
        // Dual maximize (HORZ + VERT together) is treated as true fullscreen.
        let was_both = self.clients[idx].maximized_horz && self.clients[idx].maximized_vert;
        if is_horz {
            self.clients[idx].maximized_horz = want;
        } else {
            self.clients[idx].maximized_vert = want;
        }
        let now_both = self.clients[idx].maximized_horz && self.clients[idx].maximized_vert;
        let was_fs = self.clients[idx].fullscreen;
        match (was_fs, was_both, now_both) {
            // Entered dual-maximize: lift the window into true fullscreen
            // instead of merely resizing it to the monitor.
            (false, false, true) => {
                let stack_seq = self.next_stack_seq();
                self.clients[idx].fullscreen = true;
                self.clients[idx].stack_seq = stack_seq;
                let mrect = self.monitors[mi].rect;
                self.clients[idx].geom = Rect {
                    x: mrect.x,
                    y: mrect.y,
                    w: mrect.w,
                    h: mrect.h,
                };
                // Keep the tiling/floating layout state; just cover the monitor,
                // mirroring fullscreen. Stop auto-placing since we chose geometry.
                self.clients[idx].auto_place = false;
                // Hide floating windows visible on this monitor, mirroring
                // fullscreen entry.
                let to_hide: Vec<usize> = self
                    .clients
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| {
                        c.mon == mi && c.floating && !c.fullscreen && self.is_visible(c)
                    })
                    .map(|(i, _)| i)
                    .collect();
                for i in to_hide {
                    self.clients[i].fs_hidden = true;
                }
                let _ = self.sync_client_wm_state(&self.clients[idx]);
                self.dock_reveal(mi);
                return self.arrange();
            }
            // Left dual-maximize while fullscreen: treat the whole dual-maximize
            // as atomic. Exit fullscreen, restore geometry, clear both flags.
            (true, true, false) => {
                self.clients[idx].maximized_horz = false;
                self.clients[idx].maximized_vert = false;
                self.clients[idx].fullscreen = false;
                self.clients[idx].stack_seq = self.next_stack_seq();
                let saved_geom = self.clients[idx].saved_geom.take();
                let saved_floating = self.clients[idx].saved_floating;
                self.clients[idx].floating = saved_floating;
                self.clients[idx].saved_floating = false;
                if let Some(g) = saved_geom {
                    self.clients[idx].geom = g;
                }
                // If it was tiled before, ensure it's back in the tree.
                if !saved_floating {
                    if !self.monitors[mi]
                        .tree
                        .as_ref()
                        .is_some_and(|t| t.has_leaf(win))
                    {
                        let area = self.tile_area(mi);
                        let tree = &mut self.monitors[mi].tree;
                        *tree = Some(tree::append(tree.take(), win, area));
                    }
                }
                // Un-hide every floating window hidden by fullscreen.
                for c in self.clients.iter_mut() {
                    if c.mon == mi && c.fs_hidden {
                        c.fs_hidden = false;
                    }
                }
                let _ = self.sync_client_wm_state(&self.clients[idx]);
                self.dock_reveal(mi);
                return self.arrange();
            }
            _ => {}
        }
        let mrect = self.monitors[mi].rect;
        let any_max = self.clients[idx].maximized_horz || self.clients[idx].maximized_vert;
        if any_max {
            let mut g = self.clients[idx]
                .saved_geom
                .unwrap_or(self.clients[idx].geom);
            if self.clients[idx].maximized_horz {
                g.x = mrect.x;
                g.w = mrect.w;
            } else if let Some(saved) = self.clients[idx].saved_geom {
                g.x = saved.x;
                g.w = saved.w;
            }
            if self.clients[idx].maximized_vert {
                g.y = mrect.y;
                g.h = mrect.h;
            } else if let Some(saved) = self.clients[idx].saved_geom {
                g.y = saved.y;
                g.h = saved.h;
            }
            self.clients[idx].floating = true;
            self.clients[idx].geom = g;
            // Maximizing chooses an explicit geometry; stop auto-placing.
            self.clients[idx].auto_place = false;
        } else {
            // restore
            if let Some(saved) = self.clients[idx].saved_geom.take() {
                self.clients[idx].geom = saved;
            }
            self.clients[idx].floating = self.clients[idx].saved_floating;
            self.clients[idx].saved_floating = false;
            if !self.clients[idx].floating {
                if !self.monitors[mi]
                    .tree
                    .as_ref()
                    .is_some_and(|t| t.has_leaf(win))
                {
                    let area = self.tile_area(mi);
                    let tree = &mut self.monitors[mi].tree;
                    *tree = Some(tree::append(tree.take(), win, area));
                }
            }
        }
        let _ = self.sync_client_wm_state(&self.clients[idx]);
        Ok(())
    }

    fn key_press(&mut self, e: KeyPressEvent) -> Result {
        let Some(&sym) = self.keysyms.get((e.detail - self.min_keycode) as usize) else {
            return Ok(());
        };
        let state = u16::from(e.state) & CLEAN_MASK;
        let actions: Vec<Action> = self
            .keys
            .iter()
            .filter(|k| k.keysym == sym && k.mods == state)
            .map(|k| k.action)
            .collect();
        if actions.is_empty() {
            return Ok(());
        }
        self.sync_selmon_to_pointer()?;

        // During a pointer drag/resize, don't interrupt the grab. Queue keybinds
        // and run them after the pointer is released. Pressing the same action
        // twice while waiting cancels it (e.g. Super+F twice = no-op).
        if self.pointer_grabbed {
            for action in actions {
                if let Some(pos) = self
                    .deferred_actions
                    .iter()
                    .position(|a| Self::actions_cancel(a, &action))
                {
                    self.deferred_actions.remove(pos);
                } else {
                    self.deferred_actions.push(action);
                }
            }
            return Ok(());
        }

        let mut window_key_added = false;
        for action in actions {
            match action {
                Action::MoveWindow(dir) => {
                    window_key_added |= self.window_keys.add(e.detail, dir, WindowKeyMode::Move);
                }
                Action::ResizeWindow(dir, amount) => {
                    window_key_added |=
                        self.window_keys
                            .add(e.detail, dir, WindowKeyMode::Resize(amount));
                }
                _ => self.run(action)?,
            }
        }
        if window_key_added {
            self.apply_held_window_keys(true)?;
        }
        Ok(())
    }

    /// Two deferred actions cancel when repeating them would be a no-op.
    fn actions_cancel(a: &Action, b: &Action) -> bool {
        use Action::*;
        match (a, b) {
            (ToggleFullScreen, ToggleFullScreen)
            | (ToggleFloating, ToggleFloating)
            | (ToggleBar, ToggleBar)
            | (ToggleGaps, ToggleGaps)
            | (Iconify, Iconify)
            | (Deiconify, Deiconify)
            | (ViewAll, ViewAll)
            | (TagAll, TagAll)
            | (ViewPrev, ViewPrev)
            | (Zoom, Zoom)
            | (KillClient, KillClient)
            | (ForceKillClient, ForceKillClient)
            | (Restart, Restart)
            | (Finder, Finder)
            | (FinderOcr, FinderOcr)
            | (ClipboardToggle, ClipboardToggle) => true,
            (View(x), View(y))
            | (ToggleView(x), ToggleView(y))
            | (Tag(x), Tag(y))
            | (ToggleTag(x), ToggleTag(y)) => x == y,
            (ShiftView(x), ShiftView(y))
            | (FocusStack(x), FocusStack(y))
            | (MoveStack(x), MoveStack(y))
            | (FocusMon(x), FocusMon(y))
            | (TagMon(x), TagMon(y)) => x == y,
            (IncrGaps(sa, da), IncrGaps(sb, db)) => {
                std::mem::discriminant(sa) == std::mem::discriminant(sb) && da == db
            }
            (ResizeWindow(da, aa), ResizeWindow(db, ab)) => da == db && aa == ab,
            (MoveWindow(da), MoveWindow(db)) => da == db,
            (Spawn(x), Spawn(y)) => x == y,
            (VolumeDown, VolumeDown)
            | (VolumeUp, VolumeUp)
            | (BrightnessDown, BrightnessDown)
            | (BrightnessUp, BrightnessUp) => true,
            _ => false,
        }
    }

    /// Finder and the clipboard always win over the OSD: close it immediately
    /// so the two never fight over `barcenterwin`.
    fn dismiss_osd(&mut self) {
        if self.osd.take().is_none() {
            return;
        }
        self.notification.set_center_deferred(false, Instant::now());
        let _ = self.sync_center_class();
        let win = self.monitors[self.selmon].barcenterwin;
        if win != 0 {
            self.force_windows.borrow_mut().insert(win);
        }
        self.bar_dirty = true;
    }

    fn show_osd(&mut self, kind: OsdKind, value: i32, muted: bool) {
        // Do not pop an OSD over a modal launcher or the clipboard strip.
        if self.finder.is_active() || self.clipboard.is_active() {
            return;
        }
        let now = Instant::now();
        let width = Self::osd_target_width(self.bar_h());
        let max_value = if matches!(kind, OsdKind::Volume) { 150 } else { 100 };
        let value = value.clamp(0, max_value);
        let fill_target = (value.min(100)) as f32;
        // Animate from the fill the user currently sees (including mid-animation),
        // so rapid key presses never jump to a stale or guessed value.
        let fill_from = self.osd.as_ref().map_or(fill_target, |o| o.fill_value);
        self.osd = Some(Osd {
            kind,
            value,
            muted,
            shown_at: now,
            width,
            anim_started: now,
            fill_from,
            fill_value: fill_from,
        });
        // Notifications keep arriving, but stay off the center bar until the
        // OSD's timeout releases them.
        self.notification.set_center_deferred(true, now);
        // Expose the OSD via the center window's WM_CLASS as `state-notify`.
        let _ = self.sync_center_class();
        // Force redraw of center bar on selected monitor.
        let win = self.monitors[self.selmon].barcenterwin;
        if win != 0 {
            self.force_windows.borrow_mut().insert(win);
        }
        self.bar_dirty = true;
    }

    fn osd_active(&self) -> bool {
        self.osd
            .as_ref()
            .is_some_and(|o| o.shown_at.elapsed() < OSD_TIMEOUT)
    }

    #[allow(dead_code)]
    fn osd_active_on(&self, mi: usize) -> bool {
        mi == self.selmon && self.osd_active()
    }

    fn tick_osd(&mut self, now: Instant) -> bool {
        if self
            .osd
            .as_ref()
            .is_some_and(|o| now.saturating_duration_since(o.shown_at) >= OSD_TIMEOUT)
        {
            self.dismiss_osd();
            return true;
        }
        let mut changed = false;
        if let Some(o) = self.osd.as_mut() {
            let elapsed = now.saturating_duration_since(o.anim_started);
            let t =
                (elapsed.as_millis().min(OSD_FILL.as_millis()) as f32) / OSD_FILL.as_millis() as f32;
            let eased = 1.0 - (1.0 - t).powi(3);
            let target_fill = (o.value.min(100)) as f32;
            let fill = o.fill_from + ((target_fill - o.fill_from) * eased);
            // Snap at the end so the displayed bar always lands on the real fill target.
            let fill = if t >= 1.0 { target_fill } else { fill };
            if (fill - o.fill_value).abs() >= 0.5 || (t >= 1.0 && (fill - o.fill_value).abs() > f32::EPSILON) {
                o.fill_value = fill;
                changed = true;
            }
        }
        if changed {
            self.bar_dirty = true;
        }
        changed
    }

    fn volume_visual_state(&self) -> Option<(i32, bool)> {
        self.osd
            .as_ref()
            .filter(|o| matches!(o.kind, OsdKind::Volume))
            .map(|o| (o.value, o.muted))
    }

    fn adjust_volume(&mut self, delta: i32) -> Result {
        // One-way update: use the current visual state as the source of truth for
        // repeated presses, so async pactl applies and sink switches cannot race
        // the next keypress back to a stale/default value. Only read the real sink
        // when there is no active volume visual to continue from.
        let (current, muted) = self
            .volume_visual_state()
            .or_else(read_volume)
            .unwrap_or((0, false));
        let target = (current + delta).clamp(0, 150);
        self.show_osd(OsdKind::Volume, target, muted);
        spawn(&format!("/usr/bin/pactl set-sink-volume @DEFAULT_SINK@ {target}%"))?;
        Ok(())
    }

    fn toggle_mute(&mut self) -> Result {
        let (value, muted) = self
            .volume_visual_state()
            .or_else(read_volume)
            .unwrap_or((0, false));
        let target_muted = !muted;
        let arg = if target_muted { "1" } else { "0" };
        self.show_osd(OsdKind::Volume, value, target_muted);
        spawn(&format!("/usr/bin/pactl set-sink-mute @DEFAULT_SINK@ {arg}"))?;
        Ok(())
    }

    fn adjust_brightness(&mut self, delta: i32) -> Result {
        let current = read_brightness().unwrap_or_else(|| {
            self.osd
                .as_ref()
                .filter(|o| matches!(o.kind, OsdKind::Brightness))
                .map_or(0, |o| o.value)
        });
        let target = (current + delta).clamp(0, 100);
        spawn(&format!("/usr/bin/light -S {target}"))?;
        self.show_osd(OsdKind::Brightness, target, false);
        Ok(())
    }

    fn run(&mut self, action: Action) -> Result {
        match action {
            Action::View(t) => self.view(t),
            Action::ToggleView(t) => self.toggleview(t),
            Action::Tag(t) => self.tag(t),
            Action::ToggleTag(t) => self.toggletag(t),
            Action::ViewAll => self.view(!0),
            Action::TagAll => self.tag(!0),
            Action::ViewPrev => self.view(0),
            Action::ShiftView(d) => self.shiftview(d),
            Action::FocusStack(d) => self.focusstack(d),
            Action::MoveStack(d) => self.movestack(d),
            Action::Zoom => self.zoom(),
            Action::ToggleFloating => self.togglefloating(),
            Action::ToggleFullScreen => self.toggle_fullscreen(),
            Action::Iconify => self.iconify(),
            Action::Deiconify => self.deiconify(),
            Action::KillClient => self.killclient(),
            Action::ForceKillClient => self.forcekillclient(),
            Action::FocusMon(d) => self.focusmon(d),
            Action::TagMon(d) => self.tagmon(d),
            Action::ToggleBar => self.togglebar(),
            Action::ToggleGaps => self.togglegaps(),
            Action::DefaultGaps => self.defaultgaps(),
            Action::IncrGaps(scope, d) => self.incrgaps(scope, d),
            Action::ResizeWindow(dir, amount) => self.resize_window(dir, amount),
            Action::MoveWindow(dir) => self.move_window(dir),
            Action::Finder => return self.finder_toggle(),
            Action::ClipboardToggle => return self.clipboard_toggle(),
            Action::FinderOcr => {
                // Like dwm, OCR selects a region before Finder opens; the
                // worker's result becomes the initial query. Pressing it while
                // Finder is already modal is a no-op.
                if self.finder.is_active() {
                    return Ok(());
                }
                let dpy = self.drw.dpy();
                if let Err(err) = self.finder.ocr(dpy) {
                    self.finder.clear_ocr();
                    return Err(err);
                }
                return Ok(());
            }
            Action::Restart => {
                self.restart = true;
                Ok(())
            }
            Action::VolumeDown => self.adjust_volume(-5),
            Action::VolumeUp => self.adjust_volume(5),
            Action::VolumeMute => self.toggle_mute(),
            Action::BrightnessDown => self.adjust_brightness(-5),
            Action::BrightnessUp => self.adjust_brightness(5),
            Action::Spawn(cmd) => spawn(cmd),
        }
    }

    /// Grabs the pointer and calls `on_motion` with the newest position once
    /// the queued motion events are drained, so a burst of moves costs one
    /// update. `win` carries `_NO_ANIMATION` for the length of the drag. Returns
    /// the release position, or `None` if the grab failed.
    fn drag_pointer(
        &mut self,
        win: Window,
        cursor: u32,
        throttle_motion: bool,
        mut on_motion: impl FnMut(&mut Wm, i32, i32) -> Result,
    ) -> Result<Option<(i32, i32)>> {
        let reply = self
            .conn
            .grab_pointer(
                false,
                self.root,
                EventMask::BUTTON_MOTION | EventMask::BUTTON_RELEASE,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                NONE,
                cursor,
                CURRENT_TIME,
            )?
            .reply()?;
        if reply.status != GrabStatus::SUCCESS {
            return Ok(None);
        }
        self.set_no_animation(win, true)?;
        self.pointer_grabbed = true;
        let mut last_frame = Instant::now();
        let mut last_bar_tick = Instant::now();
        let mut latest = None;
        let mut end: Option<(i32, i32)> = None;
        let result = (|| -> Result {
            loop {
                // dwm's drag_next_event() blocks on the X connection until an event
                // arrives or the next bar tick is due. Sleeping and polling at a
                // fixed 5 ms here burns CPU and adds a wakeup of latency to every
                // pointer update.
                let mut pending = self.conn.poll_for_event()?;
                if pending.is_none() {
                    self.wait_event(DRAG_FRAME.saturating_sub(last_frame.elapsed()))?;
                    pending = self.conn.poll_for_event()?;
                }
                while let Some(event) = pending {
                    match event {
                        Event::MotionNotify(e) => latest = Some((e.root_x as i32, e.root_y as i32)),
                        Event::ButtonRelease(e) => {
                            let pos = (e.root_x as i32, e.root_y as i32);
                            on_motion(self, pos.0, pos.1)?;
                            end = Some(pos);
                            return Ok(());
                        }
                        other => self.handle(other)?,
                    }
                    pending = self.conn.poll_for_event()?;
                }
                // dwm's movemouse() applies the newest queued position right after
                // draining the motion burst; only resizemouse() uses the 60 Hz gate.
                if !throttle_motion && let Some((x, y)) = latest.take() {
                    on_motion(self, x, y)?;
                }
                // Apply only the newest resize position, at most once per frame.
                if last_frame.elapsed() >= DRAG_FRAME {
                    if throttle_motion && let Some((x, y)) = latest.take() {
                        on_motion(self, x, y)?;
                    }
                    last_frame = Instant::now();
                }
                // Bar animation uses the main loop's 16.67 ms grid, not the
                // 16 ms pointer gate, so drags cannot run a second clock.
                if last_bar_tick.elapsed() >= BAR_TICK {
                    self.refresh()?;
                    last_bar_tick = Instant::now();
                }
            }
        })();
        self.pointer_grabbed = false;
        let _ = self.conn.ungrab_pointer(CURRENT_TIME);
        let _ = self.set_no_animation(win, false);
        let _ = self.conn.flush();
        // Run any keybinds pressed during the drag after cleanup/release.
        self.flush_deferred_actions()?;
        result.map(|_| end)
    }

    /// Run keybind actions that were pressed during a pointer drag/resize.
    fn flush_deferred_actions(&mut self) -> Result {
        if self.deferred_actions.is_empty() {
            return Ok(());
        }
        let actions = std::mem::take(&mut self.deferred_actions);
        for action in actions {
            self.run(action)?;
        }
        Ok(())
    }

    /// Waits until the X connection has an event or `timeout` expires. The
    /// main loop uses this instead of an unconditional sleep, so an event is
    /// handled as soon as it arrives like C dwm's blocking `XNextEvent`.
    /// Round up: truncating a fractional-millisecond deadline made the 60 fps
    /// clock cadence slightly slower than the requested 16.67 ms interval.
    pub fn wait_event(&self, timeout: Duration) -> Result {
        let mut pfd = libc::pollfd {
            fd: self.conn.stream().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let nanos = timeout.as_nanos();
        let mut ms = nanos / 1_000_000;
        if !nanos.is_multiple_of(1_000_000) {
            ms += 1;
        }
        let ms = ms.min(i32::MAX as u128) as i32;
        if unsafe { libc::poll(&mut pfd, 1, ms) } < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                return Err(err.into());
            }
        }
        Ok(())
    }

    /// Main-loop wait: X events and libinput gestures share one poll. The
    /// existing `wait_event` stays X-only for pointer drags so a grab does not
    /// start a workspace swipe mid-move.
    pub fn wait_event_with_touchpad(&mut self, timeout: Duration) -> Result {
        let nanos = timeout.as_nanos();
        let mut ms = nanos / 1_000_000;
        if !nanos.is_multiple_of(1_000_000) {
            ms += 1;
        }
        let ms = ms.min(i32::MAX as u128) as i32;
        let input_fd = if self.bar_suspended {
            -1
        } else {
            self.touchpad_input
                .as_ref()
                .map_or(-1, |input| input.as_raw_fd())
        };
        let wake_fd = self.clipboard.capture_wake_fd().unwrap_or(-1);
        let frame_fd = if crate::config::use_vulkan_backend() {
            crate::vk_render::frame_fd()
        } else {
            -1
        };
        let mut pfds = [
            libc::pollfd {
                fd: self.conn.stream().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: input_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: frame_fd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        if unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, ms) } < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                return Err(err.into());
            }
        }
        if pfds[2].revents != 0 && self.clipboard.drain_capture_wake() {
            // A capture worker finished; force refresh so the new entry and
            // notice popup are integrated on this loop iteration.
            self.bar_dirty = true;
        }
        let input_events = pfds[1].revents;
        if input_events & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            // A broken libinput fd stays readable and would spin the loop.
            self.disable_touchpad();
            eprintln!("rwm: disabling touchpad gestures after a libinput fd error");
        } else if input_events & libc::POLLIN != 0 {
            self.dispatch_touchpad()?;
        }
        Ok(())
    }

    /// Presents popup frames whose GPU work has finished. Vulkan frames are
    /// submitted without blocking the event loop, so their XRender presentation
    /// happens here once the frame-done descriptor reports completion.
    pub fn present_ready_frames(&mut self) -> Result {
        if crate::config::use_vulkan_backend() {
            crate::vk_render::frame_drain();
        }
        let was_pending = self.finder.has_pending_frame();
        let redraw = self.finder.present_ready(&mut self.drw)?;
        // The marker follows the presented row, so it moves with the frame
        // that now shows the new selection instead of one frame later.
        if was_pending && !self.finder.has_pending_frame() {
            self.finder_marker()?;
        }
        if redraw {
            self.finder_draw()?;
        }
        Ok(())
    }

    /// C dwm's `init_touchpad_swipes()`. Failure is non-fatal: keyboard tag
    /// switching keeps working exactly as before.
    fn init_touchpad(&mut self) {
        let mut input = Libinput::new_with_udev(TouchpadInterface);
        if input.udev_assign_seat("seat0").is_err() {
            eprintln!("rwm: unable to initialize libinput touchpad gestures");
            return;
        }
        // Like C, ignore the initial dispatch result: the fd stays readable
        // until a later call can process pending device events.
        let _ = input.dispatch();
        // `udev_assign_seat` adds every device in the seat. Process the queued
        // DeviceAdded events now so the mouse and keyboard are suspended before
        // the main loop starts polling (a queued libinput event does not
        // necessarily keep the fd readable, so waiting for the next dispatch
        // would leave them enabled until the pointer first moves).
        let events: Vec<InputEvent> = (&mut input).collect();
        for event in events {
            if let InputEvent::Device(DeviceEvent::Added(added)) = event {
                suspend_without_gestures(&added.device());
            }
        }
        self.touchpad_input = Some(input);
    }

    fn dispatch_touchpad(&mut self) -> Result {
        let dispatched = match self.touchpad_input.as_mut() {
            Some(input) => input.dispatch(),
            None => return Ok(()),
        };
        if let Err(err) = dispatched {
            self.touchpad_failures += 1;
            // A single transient failure is fine; a readable fd that keeps
            // failing dispatch would otherwise burn CPU every loop iteration.
            if self.touchpad_failures >= 3 {
                eprintln!("rwm: disabling touchpad gestures after libinput errors: {err}");
                self.disable_touchpad();
            }
            return Ok(());
        }
        self.touchpad_failures = 0;
        // Only gestures and device add/remove can affect the swipe logic.
        // Keeping pointer motion out of the queue avoids allocating and
        // matching an event for every motion frame the touchpad reports.
        let events: Vec<InputEvent> = self.touchpad_input.as_mut().map_or_else(Vec::new, |input| {
            input
                .filter(|event| matches!(event, InputEvent::Gesture(_) | InputEvent::Device(_)))
                .collect()
        });
        for event in events {
            self.handle_touchpad_event(event)?;
        }
        Ok(())
    }

    fn handle_touchpad_event(&mut self, event: InputEvent) -> Result {
        // EventTrait works on the top-level event too, so device removal and
        // gesture events can share the same comparison.
        let device = event.device();
        match event {
            InputEvent::Device(DeviceEvent::Removed(_)) => {
                if self.touchpad_device.as_ref() == Some(&device) {
                    self.finish_swipe(true)?;
                    self.touchpad_device = None;
                    self.reset_swipe_transient();
                }
            }
            // Hotplugged devices are added to the same seat, so apply the same
            // gesture-only filter to them.
            InputEvent::Device(DeviceEvent::Added(added)) => {
                suspend_without_gestures(&added.device());
            }
            InputEvent::Device(_) => {}
            InputEvent::Gesture(GestureEvent::Swipe(swipe)) => {
                let fingers = swipe.finger_count();
                match swipe {
                    GestureSwipeEvent::Begin(_) => {
                        if fingers != 3 || self.touchpad_device.is_some() {
                            return Ok(());
                        }
                        if !device.has_capability(DeviceCapability::Gesture) {
                            return Ok(());
                        }
                        let width = device
                            .size()
                            .filter(|(width, _)| *width > 1.0)
                            .map_or(TOUCHPAD_DEFAULT_WIDTH_MM, |(width, _)| width);
                        self.touchpad_device = Some(device);
                        self.swipe.monitor = Some(self.selmon);
                        self.swipe.dx_mm = 0.0;
                        self.swipe.dy_mm = 0.0;
                        self.swipe.active = false;
                        self.swipe.marker_active = false;
                        self.swipe.base = None;
                        self.swipe.target = None;
                        self.swipe.width_mm = width;
                    }
                    GestureSwipeEvent::Update(update) => {
                        if self.touchpad_device.as_ref() != Some(&device) || fingers != 3 {
                            return Ok(());
                        }
                        self.swipe.dx_mm += update.dx();
                        self.swipe.dy_mm += update.dy();
                        if !self.swipe.active {
                            if self.swipe.dx_mm.abs() <= self.swipe.dy_mm.abs() * 1.25 {
                                return Ok(());
                            }
                            let direction = if self.swipe.dx_mm > 0.0 { 1 } else { -1 };
                            let Some(mi) = self.swipe.monitor else {
                                return Ok(());
                            };
                            let m = &self.monitors[mi];
                            if mi != self.selmon || m.curtag == 0 || m.curtag > TAG_COUNT as usize {
                                return Ok(());
                            }
                            let current = m.curtag - 1;
                            let target = wrap_tag(current as i32 - direction);
                            self.swipe.direction = direction;
                            if !self.begin_swipe(mi, current, target, direction) {
                                return Ok(());
                            }
                        }
                        self.update_swipe(true)?;
                    }
                    GestureSwipeEvent::End(end) => {
                        if self.touchpad_device.as_ref() != Some(&device) || fingers != 3 {
                            return Ok(());
                        }
                        let cancelled = end.cancelled();
                        self.finish_swipe(cancelled)?;
                        self.touchpad_device = None;
                        self.reset_swipe_transient();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn reset_swipe_transient(&mut self) {
        self.swipe.monitor = None;
        self.swipe.base = None;
        self.swipe.target = None;
        self.swipe.dx_mm = 0.0;
        self.swipe.dy_mm = 0.0;
        self.swipe.active = false;
        self.swipe.marker_active = false;
        self.swipe.saved.clear();
    }

    /// Stop polling a libinput context that can no longer make progress.
    /// Leaving a broken fd in `poll()` makes it return immediately forever.
    fn disable_touchpad(&mut self) {
        if self.touchpad_input.is_none() && self.touchpad_device.is_none() {
            return;
        }
        if self.swipe.active {
            let _ = self.finish_swipe(true);
        }
        self.touchpad_input = None;
        self.touchpad_device = None;
        self.touchpad_failures = 0;
        self.reset_swipe_transient();
    }

    /// Fullscreen-idle guard: suspending the libinput context closes its fd and
    /// removes devices from libinput's event loop, so pointer motion cannot wake
    /// the main poll while the bar is suspended. Gestures are not needed in this
    /// state; resume rebuilds device state on the next libinput dispatch.
    fn set_touchpad_suspended(&mut self, suspended: bool) {
        if self.touchpad_input.is_none() {
            return;
        }
        if suspended {
            if self.touchpad_device.is_some() {
                let _ = self.finish_swipe(true);
            }
            self.touchpad_device = None;
            self.reset_swipe_transient();
            if let Some(input) = self.touchpad_input.as_mut() {
                input.suspend();
            }
        } else {
            let resumed = self
                .touchpad_input
                .as_mut()
                .is_some_and(|input| input.resume().is_ok());
            if !resumed {
                eprintln!("rwm: unable to resume libinput touchpad gestures");
                self.touchpad_input = None;
                self.touchpad_device = None;
                self.touchpad_failures = 0;
                self.reset_swipe_transient();
                return;
            }
            self.touchpad_failures = 0;
            let dispatch = self.touchpad_input.as_mut().map(|input| input.dispatch());
            if let Some(Err(err)) = dispatch {
                eprintln!("rwm: disabling touchpad gestures after resume dispatch error: {err}");
                self.disable_touchpad();
            }
        }
    }

    /// The tag strip shows the destination while the slide is past halfway.
    /// Root EWMH state still names the committed desktop.
    fn preview_selected_tags(&self, mi: usize) -> Option<u32> {
        if self.swipe.active && self.swipe.marker_active && self.swipe.monitor == Some(mi) {
            self.swipe.target.map(|tag| 1u32 << tag)
        } else {
            None
        }
    }

    /// Layout of `target` without publishing it. The tagset and bar geometry
    /// are changed only long enough for the read-only layout helpers, then
    /// restored before any X request or bar draw.
    fn target_geometry(
        &mut self,
        mi: usize,
        target: usize,
    ) -> (HashMap<Window, Rect>, Option<Window>) {
        let (saved_tagset, saved_showbar, saved_bar) = {
            let m = &self.monitors[mi];
            (
                m.tagset[m.seltags],
                m.showbar,
                (m.wx, m.wy, m.ww, m.wh, m.by),
            )
        };
        {
            let m = &mut self.monitors[mi];
            m.tagset[m.seltags] = 1u32 << target;
            m.showbar = m.showbars[target + 1];
        }
        self.update_bar_pos(mi);

        let mut boxes: HashMap<Window, Rect> = self.layout_mon(mi).into_iter().collect();
        let fullscreen = self.fullscreen_windows(mi);
        let owner = fullscreen.first().map(|(_, win)| *win);
        let mrect = self.monitors[mi].rect;
        for (_, win) in fullscreen {
            boxes.insert(win, mrect);
        }
        let other: Vec<(Window, Rect)> = self
            .clients
            .iter()
            .filter(|c| c.mon == mi && (c.floating || c.dragging))
            .map(|c| (c.win, c.geom))
            .collect();
        for (win, geom) in other {
            boxes.entry(win).or_insert(geom);
        }

        let m = &mut self.monitors[mi];
        m.tagset[m.seltags] = saved_tagset;
        m.showbar = saved_showbar;
        (m.wx, m.wy, m.ww, m.wh, m.by) = saved_bar;
        (boxes, owner)
    }

    /// C dwm's `begin_touchpad_swipe()`. X geometry and incoming-window map
    /// state follow the preview; the tagset, `c.hidden`, the tiling tree and
    /// EWMH desktop properties keep describing the committed tag.
    fn begin_swipe(&mut self, mi: usize, base: usize, target: usize, direction: i32) -> bool {
        if self.finder.is_active()
            || self.clipboard.is_active()
            || mi != self.selmon
            || base >= TAG_COUNT as usize
            || target >= TAG_COUNT as usize
        {
            return false;
        }
        let current_tags = self.monitors[mi].tagset[self.monitors[mi].seltags];
        if !current_tags.is_power_of_two()
            || current_tags != 1u32 << base
            || self.monitors[mi].curtag != base + 1
        {
            return false;
        }
        if !self.clients.iter().any(|c| c.mon == mi) {
            return false;
        }

        let target_bit = 1u32 << target;
        let (target_boxes, target_owner) = self.target_geometry(mi, target);
        // (window, committed geometry, tags, hidden, floating, fullscreen, fs_hidden)
        let seeds: Vec<(Window, Rect, u32, bool, bool, bool, bool)> = self
            .clients
            .iter()
            .filter(|c| c.mon == mi)
            .map(|c| (c.win, c.geom, c.tags, c.hidden, c.floating, c.fullscreen, c.fs_hidden))
            .collect();

        let mut saved = Vec::with_capacity(seeds.len());
        let mut to_map = Vec::new();
        let ww = self.monitors[mi].ww;
        for (win, geom, tags, hidden, floating, fullscreen, fs_hidden) in seeds {
            let is_current = tags & current_tags != 0;
            let is_target = tags & target_bit != 0;
            let was_mapped = self
                .client_maps
                .borrow()
                .get(&win)
                .is_some_and(|state| state.mapped);
            let target_geom = target_boxes.get(&win).copied().unwrap_or(geom);
            let slides = is_current != is_target;

            if slides && (is_current || was_mapped) {
                let _ = self.set_no_animation(win, true);
            }
            let (x, y, w, h) = if !is_current && is_target {
                (
                    target_geom.x - direction * ww,
                    target_geom.y,
                    target_geom.w,
                    target_geom.h,
                )
            } else {
                (geom.x, geom.y, geom.w, geom.h)
            };
            let _ = self.conn.configure_window(
                win,
                &ConfigureWindowAux::new()
                    .x(x)
                    .y(y)
                    .width(w.max(1))
                    .height(h.max(1)),
            );

            if is_target
                && !is_current
                && !was_mapped
                && !hidden
                && Self::map_allowed(win, floating, fullscreen, fs_hidden, target_owner)
            {
                to_map.push(win);
            }
            saved.push(SwipeClient {
                win,
                geom,
                target_geom,
                is_current,
                is_target,
                was_mapped,
                preview_mapped: false,
            });
        }

        for win in to_map {
            // AnDWM uses xmapclient() here, not a bare XMapWindow. Publishing
            // NormalState and clearing _NET_WM_STATE_HIDDEN is what makes the
            // client (and the compositor) treat the incoming window as live.
            if let Some(state) = self.client_maps.borrow_mut().get_mut(&win) {
                state.published_iconic = None;
            }
            let _ = self.wm_map(win);
            let _ = self.set_no_animation(win, true);
            if let Some(entry) = saved.iter_mut().find(|entry| entry.win == win) {
                entry.preview_mapped = true;
            }
        }
        let _ = self.conn.flush();

        self.swipe.active = true;
        self.swipe.monitor = Some(mi);
        self.swipe.base = Some(base);
        self.swipe.target = Some(target);
        self.swipe.direction = direction;
        self.swipe.marker_active = false;
        self.swipe.saved = saved;
        self.bar_dirty = true;
        true
    }

    /// Raw delta before clamping. Negative values are what triggers reversing.
    fn swipe_progress_raw(&self) -> f64 {
        let Some(mi) = self.swipe.monitor else {
            return 0.0;
        };
        swipe_progress_px(
            self.swipe.direction,
            self.swipe.dx_mm,
            self.monitors[mi].ww,
            self.swipe.width_mm,
        )
    }

    fn swipe_progress(&self) -> f64 {
        let width = self
            .swipe
            .monitor
            .map_or(0.0, |mi| self.monitors[mi].ww as f64);
        self.swipe_progress_raw().clamp(0.0, width)
    }

    fn set_swipe_animation(&self, on: bool) {
        for entry in &self.swipe.saved {
            if entry.is_current != entry.is_target && self.is_managed(entry.win) {
                let _ = self.set_no_animation(entry.win, on);
            }
        }
    }

    /// The live two-tag slide. `px` is how far the preview has travelled.
    fn position_swipe(&self, px: i32) -> Result {
        let Some(mi) = self.swipe.monitor else {
            return Ok(());
        };
        let ww = self.monitors[mi].ww;
        for entry in &self.swipe.saved {
            if !self.is_managed(entry.win) || entry.is_current == entry.is_target {
                continue;
            }
            let (x, y, w, h) = if entry.is_current {
                (
                    entry.geom.x + self.swipe.direction * px,
                    entry.geom.y,
                    entry.geom.w,
                    entry.geom.h,
                )
            } else {
                (
                    entry.target_geom.x - self.swipe.direction * ww + self.swipe.direction * px,
                    entry.target_geom.y,
                    entry.target_geom.w,
                    entry.target_geom.h,
                )
            };
            let _ = self.conn.configure_window(
                entry.win,
                &ConfigureWindowAux::new()
                    .x(x)
                    .y(y)
                    .width(w.max(1))
                    .height(h.max(1)),
            );
        }
        self.conn.flush()?;
        Ok(())
    }

    /// Restore committed geometry and iconified state, like AnDWM's
    /// `restore_touchpad_swipe_clients()`. The tagset and EWMH desktop are not
    /// changed here.
    fn restore_swipe(&mut self) -> Result {
        let ww = self.swipe.monitor.map_or(0, |mi| self.monitors[mi].ww);
        for entry in &self.swipe.saved {
            if !self.is_managed(entry.win) {
                continue;
            }
            let (x, y, w, h) = if entry.preview_mapped && !entry.is_current && entry.is_target {
                (
                    entry.target_geom.x - self.swipe.direction * ww,
                    entry.target_geom.y,
                    entry.target_geom.w,
                    entry.target_geom.h,
                )
            } else {
                (entry.geom.x, entry.geom.y, entry.geom.w, entry.geom.h)
            };
            let _ = self.conn.configure_window(
                entry.win,
                &ConfigureWindowAux::new()
                    .x(x)
                    .y(y)
                    .width(w.max(1))
                    .height(h.max(1)),
            );
            if entry.is_current != entry.is_target {
                let _ = self.set_no_animation(entry.win, false);
            }
            if entry.preview_mapped {
                // Mirror AnDWM's restore: unmap through the WM path so
                // WM_STATE becomes IconicState and _NET_WM_STATE_HIDDEN comes
                // back, then let our own UnmapNotify be consumed as ours.
                if let Some(state) = self.client_maps.borrow_mut().get_mut(&entry.win) {
                    state.published_iconic = None;
                }
                let _ = self.wm_unmap(entry.win);
            }
        }
        for entry in &mut self.swipe.saved {
            entry.preview_mapped = false;
        }
        self.conn.flush()?;
        Ok(())
    }

    fn update_swipe(&mut self, allow_chain: bool) -> Result {
        let Some(mi) = self.swipe.monitor else {
            return Ok(());
        };
        for _ in 0..(TAG_COUNT as usize + 2) {
            if !self.swipe.active {
                break;
            }
            // view() can toggle the bar, so refresh the work-area width every
            // pass instead of keeping the width from before a chained commit.
            let width = self.monitors[mi].ww;
            let progress = self.swipe_progress_raw();
            if progress >= width as f64 {
                if !allow_chain {
                    break;
                }
                // Show the completed step before committing it.
                self.position_swipe(width)?;
                if !self.chain_swipe()? {
                    break;
                }
                continue;
            }
            if progress < -TOUCHPAD_SWIPE_EPSILON {
                if !allow_chain {
                    break;
                }
                self.position_swipe(0)?;
                if !self.reverse_swipe()? {
                    break;
                }
                continue;
            }
            break;
        }
        if !self.swipe.active {
            return Ok(());
        }
        let progress = self.swipe_progress();
        let marker = progress >= self.monitors[mi].ww as f64 * 0.50;
        if self.swipe.marker_active != marker {
            self.swipe.marker_active = marker;
            self.bar_dirty = true;
        }
        self.position_swipe(progress as i32)?;
        Ok(())
    }

    /// One full screen was crossed: commit it through `view()` (the only path
    /// that emits `_NET_CURRENT_DESKTOP`), then preview the next neighbour.
    fn chain_swipe(&mut self) -> Result<bool> {
        let Some(mi) = self.swipe.monitor else {
            return Ok(false);
        };
        let (Some(base), Some(target)) = (self.swipe.base, self.swipe.target) else {
            return Ok(false);
        };
        if !self.swipe.active || mi != self.selmon || self.tags_of(mi) != 1u32 << base {
            return Ok(false);
        }
        let committed = target;
        let next = wrap_tag(committed as i32 - self.swipe.direction);
        let step_mm = self.swipe.width_mm / TOUCHPAD_SWIPE_SPEED;
        self.swipe.dx_mm -= self.swipe.direction as f64 * step_mm;

        self.set_swipe_animation(false);
        // Keep the finished X geometry: view()/arrange() will replace it. Do
        // not restore or unmap, or the swap visibly jumps backwards first.
        self.swipe.saved.clear();
        self.swipe.active = false;
        self.swipe.marker_active = false;
        self.bar_dirty = true;
        self.view(1u32 << committed)?;

        self.swipe.base = Some(committed);
        self.swipe.target = Some(next);
        if !self.begin_swipe(mi, committed, next, self.swipe.direction) {
            self.swipe.dx_mm = 0.0;
        }
        Ok(true)
    }

    /// The fingers crossed back through the starting point. Keep the committed
    /// tag, restore the old preview, then open the neighbour on the other side.
    fn reverse_swipe(&mut self) -> Result<bool> {
        let Some(mi) = self.swipe.monitor else {
            return Ok(false);
        };
        let Some(base) = self.swipe.base else {
            return Ok(false);
        };
        if !self.swipe.active {
            return Ok(false);
        }
        let target = wrap_tag(base as i32 + self.swipe.direction);
        self.set_swipe_animation(false);
        self.restore_swipe()?;
        self.swipe.saved.clear();
        self.swipe.active = false;
        self.swipe.marker_active = false;
        self.swipe.direction = -self.swipe.direction;
        self.swipe.target = Some(target);
        self.bar_dirty = true;
        if !self.begin_swipe(mi, base, target, self.swipe.direction) {
            self.swipe.dx_mm = 0.0;
        }
        Ok(true)
    }

    /// Nine eased frames, like AnDWM's `clock_nanosleep` loop.
    fn animate_swipe(&mut self, commit: bool) -> Result {
        let Some(mi) = self.swipe.monitor else {
            return Ok(());
        };
        let width = self.monitors[mi].ww;
        let start = self.swipe_progress() as i32;
        for step in 1..=TOUCHPAD_SWIPE_RETURN_STEPS {
            let t = step as f64 / TOUCHPAD_SWIPE_RETURN_STEPS as f64;
            let eased = t * t * (3.0 - 2.0 * t);
            let px = if commit {
                start + ((width - start) as f64 * eased + 0.5) as i32
            } else {
                (start as f64 * (1.0 - eased) + 0.5) as i32
            };
            self.position_swipe(px)?;
            thread::sleep(TOUCHPAD_SWIPE_RETURN_DELAY);
        }
        Ok(())
    }

    /// C dwm's `finish_touchpad_swipe()`. A commit keeps the preview geometry
    /// until `view()` performs the normal tag transition and layout.
    fn finish_swipe(&mut self, cancelled: bool) -> Result {
        if !self.swipe.active {
            return Ok(());
        }
        // Resolve a final boundary before deciding whether to promote it. A
        // cancelled gesture cannot cross a new boundary.
        self.update_swipe(!cancelled)?;
        if !self.swipe.active {
            self.swipe.monitor = None;
            self.swipe.base = None;
            self.swipe.target = None;
            self.swipe.marker_active = false;
            self.bar_dirty = true;
            return Ok(());
        }
        let Some(mi) = self.swipe.monitor else {
            return Ok(());
        };
        let commit = !cancelled
            && mi == self.selmon
            && self.swipe_progress() >= self.monitors[mi].ww as f64 * 0.50;
        if commit {
            self.set_swipe_animation(false);
            self.animate_swipe(true)?;
        } else {
            self.swipe.active = false;
            self.swipe.marker_active = false;
            self.bar_dirty = true;
            let _ = self.conn.flush();
            self.set_swipe_animation(false);
            self.animate_swipe(false)?;
            self.restore_swipe()?;
        }

        let target = self.swipe.target;
        self.swipe.active = false;
        self.swipe.marker_active = false;
        self.swipe.saved.clear();
        self.swipe.monitor = None;
        self.swipe.base = None;
        self.swipe.target = None;
        self.bar_dirty = true;
        if commit && mi == self.selmon {
            if let Some(tag) = target {
                self.view(1u32 << tag)?;
            }
        }
        Ok(())
    }

    /// A real layout pass invalidates the two-tag preview. Without this, a
    /// keyboard tag switch or a new client arriving mid-swipe would leave the
    /// preview-mapped incoming windows visible while `client_maps` still says
    /// they are hidden. Chain and finish commits clear `active` before calling
    /// `view()`, so they keep their preview geometry until the normal layout.
    fn cancel_swipe_for_layout(&mut self) -> Result {
        if self.swipe.active {
            self.finish_swipe(true)?;
        }
        Ok(())
    }

    fn set_no_animation(&self, win: Window, on: bool) -> Result {
        if on {
            self.conn.change_property32(
                PropMode::REPLACE,
                win,
                self.atoms.no_animation,
                AtomEnum::CARDINAL,
                &[1],
            )?;
        } else {
            self.conn.delete_property(win, self.atoms.no_animation)?;
        }
        Ok(())
    }

    /// Puts the floating window `win` on top, with its hover zones right above
    /// it. Raising takes a new stacking token so the next layout pass keeps it
    /// above the other floating windows instead of restoring the old order.
    /// Does nothing for below-flagged windows (e.g., PiP-as-wallpaper).
    fn raise_floating(&mut self, win: Window) -> Result {
        let Some(i) = self.client_index_of(win) else {
            return Ok(());
        };
        // Don't raise below-flagged windows (PiP-as-wallpaper)
        if self.clients[i].below {
            return Ok(());
        }
        let stack_seq = self.next_stack_seq();
        let mut client = self.clients.remove(i);
        client.stack_seq = stack_seq;
        self.clients.insert(0, client);
        self.rebuild_client_index();
        self.conn
            .configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
        // Raising a floating client must not bury a menu that was already open.
        self.raise_bars()?;
        self.invalidate_finder_stacking();
        self.place_floating(win)
    }

    /// Moves one floating window and its hover zones to their current
    /// geometry, leaving the tiled windows alone.
    fn place_floating(&mut self, win: Window) -> Result {
        self.place_floating_inner(win, true)
    }

    /// The drag path uses this with `restack = false`: raising the window once
    /// at the start of the drag already put its zones above it, so repeating
    /// eight stack requests per frame only delays the client's redraw.
    fn place_floating_inner(&mut self, win: Window, restack: bool) -> Result {
        let Some(idx) = self.client_index_of(win) else {
            return Ok(());
        };
        let (rect, _) = self.place_client(&self.clients[idx], self.clients[idx].geom)?;
        let zones = self.clients[idx].edge_wins;
        self.clients[idx].geom = rect;
        self.place_edge_zones(zones, win, rect, restack)?;
        if restack {
            // raise_floating()/client ConfigureRequest put this window and its
            // zones on top; the bars must follow them back into the top layer.
            self.raise_bars()?;
        }
        self.conn.flush()?;
        Ok(())
    }

    /// Geometry while dragging. The grab offset stays under the pointer and
    /// the window keeps its size, exactly like a floating drag.
    fn drag_geom((x, y): (i32, i32), (ox, oy): (i32, i32), current: Rect) -> Rect {
        Rect {
            x: x - ox,
            y: y - oy,
            w: current.w,
            h: current.h,
        }
    }

    /// Center of a window's current box. Used when a floating window returns
    /// to tiling with no pointer involved, so it lands where it is drawn.
    fn window_center(geom: Rect) -> (i32, i32) {
        (geom.x + geom.w as i32 / 2, geom.y + geom.h as i32 / 2)
    }

    /// Nearest tile to a point. A drop can land in a gap or on the bar, where no
    /// tile contains the pointer; Hyprland falls back to the closest node.
    fn nearest_tile<'a>(
        leaves: &'a [(Window, Rect)],
        (px, py): (i32, i32),
    ) -> Option<&'a (Window, Rect)> {
        let px = px as i64;
        let py = py as i64;
        leaves.iter().min_by_key(|(_, r)| {
            let (left, right) = (r.x as i64, r.x as i64 + r.w as i64);
            let (top, bottom) = (r.y as i64, r.y as i64 + r.h as i64);
            let dx = if px < left {
                left - px
            } else if px >= right {
                px - right
            } else {
                0
            };
            let dy = if py < top {
                top - py
            } else if py >= bottom {
                py - bottom
            } else {
                0
            };
            dx * dx + dy * dy
        })
    }

    /// Insert `win` into the tiling tree at `point` the same way a tile-mode
    /// drop does. A point on an inner gap becomes a tile of its own between the
    /// two neighbours; a point in an outer margin (or on the bar) adds a
    /// row/column on that edge. Neighbours shrink to make room in both cases.
    /// Otherwise split the tile under the point (or the closest tile). The old
    /// leaf is removed first, so a window returning from floating lands where
    /// it is actually drawn instead of in its former tile.
    fn tile_at(&mut self, win: Window, point: (i32, i32)) -> Result {
        let tm = self.monitor_at(point.0, point.1);
        let from = self.client_index_of(win).map(|idx| self.clients[idx].mon);
        if Some(tm) != from {
            self.sendmon(win, tm)?;
        }
        self.selmon = tm;
        self.monitors[tm].sel = Some(win);
        // Remove the leaf before reading the layout, just like a drop. The
        // pre-move half's aspect ratio would otherwise flip the split axis and
        // make repeated retile/drop operations alternate directions.
        {
            let tree = &mut self.monitors[tm].tree;
            *tree = tree.take().and_then(|t| t.remove(win));
        }
        let leaves: Vec<(Window, Rect)> = self.layout_mon(tm).into_iter().collect();
        // Try the gaps first. The visible leaves are exactly the ones the tree
        // layout used above, so a strip that contains the pointer is a real
        // boundary between two tiles on this monitor.
        let vis: HashSet<Window> = leaves.iter().map(|(w, _)| *w).collect();
        let area = self.tile_area(tm);
        let gaps = self.effective_gaps(tm);
        if let Some(tree) = self.monitors[tm].tree.as_mut()
            && tree.insert_in_gap(area, &vis, &gaps, point, win)
        {
            return Ok(());
        }
        // Outer margins, including the bar strip above the work area, are
        // edges rather than splits: add a row/column there instead of
        // splitting the nearest tile.
        let outer = self.monitors[tm].rect;
        if let Some(tree) = self.monitors[tm].tree.as_mut()
            && tree.insert_at_edge(outer, area, &vis, &gaps, point, win)
        {
            return Ok(());
        }
        let target = leaves
            .iter()
            .copied()
            .find(|(_, r)| r.contains(point.0, point.1))
            .or_else(|| Self::nearest_tile(&leaves, point).copied());
        match target {
            Some((target, rect)) => {
                let (new_first, side_by_side) = tree::split_for_drop(rect, point);
                if let Some(t) = self.monitors[tm].tree.as_mut() {
                    t.insert(target, win, new_first, side_by_side);
                }
            }
            None => {
                // No tile available: append beside what's left of the tree.
                // Replacing it with a single leaf would drop the hidden leaves
                // of other tags and break those tags on return.
                let area = self.tile_area(tm);
                let tree = &mut self.monitors[tm].tree;
                *tree = Some(tree::append(tree.take(), win, area));
            }
        }
        Ok(())
    }

    /// dwm's `movemouse()` with Hyprland-style dwindle dragging. A floating
    /// window follows the pointer. A tiled window is temporarily taken out of
    /// the tree at its current size, so its siblings expand while it follows
    /// the pointer. On release it is removed
    /// first, then reinserted as an even split into the tile under the pointer
    /// in the expanded layout, the same order `onWindowCreatedTiling` uses.
    /// A drop in a gap places the window between the two neighbours there.
    fn movemouse(&mut self, win: Window, (px, py): (i32, i32)) -> Result {
        let Some(client) = self
            .client_index_of(win)
            .and_then(|idx| self.clients.get(idx))
        else {
            return Ok(());
        };
        // A fullscreen window owns the whole monitor; dragging it would break
        // that, so ignore Super+drag until it leaves fullscreen.
        if client.fullscreen || client.pip_wallpaper {
            return Ok(());
        }
        let (mi, floating) = (client.mon, client.floating);
        let Some(start) = self.geometry(mi, win) else {
            return Ok(());
        };
        self.selmon = mi;
        self.monitors[mi].sel = Some(win);
        self.focus()?;
        if floating {
            self.raise_floating(win)?;
        } else {
            // Hide the tiled leaf so siblings expand into the whole workspace,
            // but keep the client visible and movable at its current size.
            if let Some(idx) = self.client_index_of(win) {
                let c = &mut self.clients[idx];
                c.dragging = true;
                c.geom = start;
            }
            // Remove the dragged window from the tree and even out its
            // row/column so both neighbours grow. Otherwise a dwindle tree
            // gives all the freed space to one sibling, and dropping the
            // window back into a gap makes the other windows jump sideways.
            let vis: HashSet<Window> = self.tiled_order(mi).into_iter().collect();
            let area = self.tile_area(mi);
            let gaps = self.effective_gaps(mi);
            if let Some(tree) = self.monitors[mi].tree.as_mut() {
                tree.prepare_for_drag(win, &vis, area, &gaps);
            }
            // Raise once at drag start. apply_layout() only restacks the zones;
            // repeated stack requests per frame delay the client's redraw.
            self.conn
                .configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
            // Ensure below-flagged windows (PiP-as-wallpaper) stay below the dragged window
            for c in self.clients.iter().rev() {
                if c.below && !c.above && self.is_visible(c) {
                    let _ = self.conn.configure_window(
                        c.win,
                        &ConfigureWindowAux::new().stack_mode(StackMode::BELOW),
                    );
                }
            }
            self.apply_layout()?;
        }
        let (ox, oy) = (px - start.x, py - start.y);
        let drag = self.drag_pointer(win, self.resize_cursors.moving, false, |wm, x, y| {
            if let Some(idx) = wm.client_index_of(win) {
                let c = &mut wm.clients[idx];
                c.geom = Self::drag_geom((x, y), (ox, oy), c.geom);
            }
            wm.place_floating_inner(win, false)
        });
        // Clear the temporary state before any layout decision, including when
        // the drag failed or the pointer grab never succeeded.
        if !floating {
            if let Some(idx) = self.client_index_of(win) {
                let c = &mut self.clients[idx];
                c.dragging = false;
            }
        }
        let end = match drag {
            Ok(end) => end,
            Err(err) => {
                self.arrange()?;
                return Err(err);
            }
        };
        // The pointer decides where the window lands, including which gap it
        // drops into (tile_at() handles the gap case for tiled windows).
        let Some(point) = end else {
            return self.arrange();
        };
        if floating {
            // A user-placed window keeps its spot across property updates.
            if let Some(idx) = self.client_index_of(win) {
                let c = &mut self.clients[idx];
                c.auto_place = false;
            }
            let tm = self.monitor_at(point.0, point.1);
            if tm != mi {
                self.sendmon(win, tm)?;
                self.selmon = tm;
                self.monitors[tm].sel = Some(win);
            }
            return self.arrange();
        }
        self.tile_at(win, point)?;
        self.arrange()
    }

    /// dwm's `resizemouse()`. A press on an edge zone resizes the tiling tree
    /// boundaries. A tiled window always stays tiled; a floating one follows
    /// the pointer at the same 60 Hz gate dwm uses.
    fn resizemouse(
        &mut self,
        win: Window,
        (mx, my): (i32, i32),
        zone: Option<(bool, bool, bool, bool)>,
    ) -> Result {
        let Some(client) = self
            .client_index_of(win)
            .and_then(|idx| self.clients.get(idx))
        else {
            return Ok(());
        };
        if client.fullscreen || client.pip_wallpaper {
            return Ok(());
        }
        let (mi, floating) = (client.mon, client.floating);
        let Some(rect) = self.geometry(mi, win) else {
            return Ok(());
        };
        self.selmon = mi;
        self.monitors[mi].sel = Some(win);
        self.focus()?;
        let edges = zone.unwrap_or_else(|| tree::resize_edges(rect, (mx, my)));
        let cursor = self.resize_cursor(Some(edges));
        if floating {
            self.raise_floating(win)?;
            self.drag_pointer(win, cursor, true, |wm, x, y| {
                let geom = tree::resize_rect(rect, edges, (x - mx, y - my));
                if let Some(idx) = wm.client_index_of(win) {
                    let c = &mut wm.clients[idx];
                    c.geom = geom;
                }
                wm.place_floating_inner(win, false)
            })?;
            if let Some(idx) = self.client_index_of(win) {
                let c = &mut self.clients[idx];
                c.auto_place = false;
            }
            return self.arrange();
        }
        let (mut lx, mut ly) = (mx, my);
        self.drag_pointer(win, cursor, true, |wm, x, y| {
            wm.resize_tiled(mi, win, edges, (x - lx, y - ly));
            (lx, ly) = (x, y);
            wm.apply_layout_mon(mi)
        })?;
        self.arrange()
    }

    /// Moves the tree boundaries next to the tiled window `win` on `edges`.
    fn resize_tiled(
        &mut self,
        mi: usize,
        win: Window,
        edges: (bool, bool, bool, bool),
        delta: (i32, i32),
    ) {
        let vis: HashSet<Window> = self.tiled_order(mi).into_iter().collect();
        let n = vis.len();
        let gaps = self.effective_gaps_for(mi, n);
        let area = self.tile_area_for(mi, n);
        if let Some(tree) = self.monitors[mi].tree.as_mut() {
            tree::resize_tiled(tree, area, &vis, &gaps, win, edges, delta);
        }
    }

    /// Keyboard resize for the focused window. A tiled client moves the tree
    /// boundary on `dir`'s edge; a floating client resizes its own box.
    fn resize_window(&mut self, dir: Direction, amount: i32) -> Result {
        let step = amount * config::KEYBOARD_RESIZE_STEP;
        self.resize_window_edges(dir.edges(), dir.delta(step))
    }

    /// Grow or shrink one or more edges at once. Combining left+top (and so
    /// on) is what makes two held resize keys act like a corner drag.
    fn resize_window_edges(
        &mut self,
        edges: (bool, bool, bool, bool),
        delta: (i32, i32),
    ) -> Result {
        let mi = self.selmon;
        let Some(win) = self.monitors[mi].sel else {
            return Ok(());
        };
        let Some(idx) = self.client_index_of(win) else {
            return Ok(());
        };
        if self.clients[idx].fullscreen || self.clients[idx].pip_wallpaper {
            return Ok(());
        }
        let floating = self.clients[idx].floating;
        let Some(rect) = self.geometry(mi, win) else {
            return Ok(());
        };
        if floating {
            self.clients[idx].geom = tree::resize_rect(rect, edges, delta);
            self.clients[idx].auto_place = false;
            self.place_floating(win)?;
            return self.arrange();
        }
        self.resize_tiled(mi, win, edges, delta);
        self.arrange()
    }

    /// Keyboard move for the focused window. A tiled client swaps with its
    /// nearest neighbour in `dir`; a floating client moves by one step.
    fn move_window(&mut self, dir: Direction) -> Result {
        let (dx, dy) = dir.delta(config::KEYBOARD_MOVE_STEP);
        self.move_window_vector(dx, dy)
    }

    /// Move the focused window in a combined direction. Floating windows
    /// shift by `(dx, dy)`; tiled windows swap with the nearest tile in that
    /// directional vector.
    fn move_window_vector(&mut self, dx: i32, dy: i32) -> Result {
        if dx == 0 && dy == 0 {
            return Ok(());
        }
        let mi = self.selmon;
        let Some(win) = self.monitors[mi].sel else {
            return Ok(());
        };
        let Some(idx) = self.client_index_of(win) else {
            return Ok(());
        };
        if self.clients[idx].fullscreen || self.clients[idx].pip_wallpaper {
            return Ok(());
        }
        if self.clients[idx].floating {
            let c = &mut self.clients[idx];
            c.geom.x += dx;
            c.geom.y += dy;
            c.auto_place = false;
            self.place_floating(win)?;
            return self.arrange();
        }
        let leaves = self.layout_mon(mi);
        let Some(target) = Self::neighbor_in_vector(&leaves, win, dx.signum(), dy.signum()) else {
            return Ok(());
        };
        let winner = self.client_index_of(win);
        let loser = self.client_index_of(target);
        if let (Some(a), Some(b)) = (winner, loser) {
            self.clients.swap(a, b);
            self.rebuild_client_index();
        }
        if let Some(tree) = self.monitors[mi].tree.as_mut() {
            tree.swap(win, target);
        }
        self.monitors[mi].sel = Some(win);
        self.arrange()
    }

    /// Apply every held direction key as one combined step. `immediate` uses
    /// the larger first-press step; the 60 Hz repeat uses the smaller one.
    fn apply_held_window_keys(&mut self, immediate: bool) -> Result {
        let (vx, vy) = self.window_keys.move_vector();
        if vx != 0 || vy != 0 {
            let step = if immediate {
                config::KEYBOARD_MOVE_STEP
            } else {
                config::KEYBOARD_REPEAT_STEP
            };
            // Normalize diagonals so two keys do not move sqrt(2) times as
            // fast as one.
            let (dx, dy) = if vx != 0 && vy != 0 {
                let diag = ((step as f64 / std::f64::consts::SQRT_2).round() as i32).max(1);
                (vx * diag, vy * diag)
            } else {
                (vx * step, vy * step)
            };
            self.move_window_vector(dx, dy)?;
        }
        for amount in [1, -1] {
            let dirs = self.window_keys.directions(WindowKeyMode::Resize(amount));
            if dirs.is_empty() {
                continue;
            }
            let step = amount
                * if immediate {
                    config::KEYBOARD_RESIZE_STEP
                } else {
                    config::KEYBOARD_REPEAT_STEP
                };
            let mut edges = (false, false, false, false);
            let mut delta = (0, 0);
            for dir in dirs {
                let e = dir.edges();
                edges = (
                    edges.0 || e.0,
                    edges.1 || e.1,
                    edges.2 || e.2,
                    edges.3 || e.3,
                );
                let d = dir.delta(step);
                delta.0 += d.0;
                delta.1 += d.1;
            }
            self.resize_window_edges(edges, delta)?;
        }
        self.window_keys.next = Instant::now() + BAR_TICK;
        Ok(())
    }

    /// One 60 Hz movement tick. X auto-repeat is ignored; `query_keymap` is
    /// the source of truth for which direction keys are still physically
    /// down, so a missed release cannot leave a window moving forever.
    fn tick_held_window_keys(&mut self) -> Result {
        if !self.window_keys.is_active() {
            return Ok(());
        }
        if self.finder.is_active()
            || self.clipboard.is_active()
            || self.notification.has_input_focus()
        {
            self.window_keys.held.clear();
            return Ok(());
        }
        let reply = self.conn.query_keymap()?.reply()?;
        self.window_keys.retain_down(|code| {
            let byte = reply.keys[usize::from(code) / 8];
            byte & (1u8 << (code % 8)) != 0
        });
        if !self.window_keys.is_active() {
            return Ok(());
        }
        if Instant::now() < self.window_keys.next {
            return Ok(());
        }
        self.apply_held_window_keys(false)
    }

    /// Nearest window in the direction `(vx, vy)` from `win`. Candidates close
    /// to that ray win, preferring a true diagonal tile when two keys are held.
    /// This walks the laid-out tiles instead of the tree, so it also works
    /// across nested dwindle splits.
    fn neighbor_in_vector(
        leaves: &[(Window, Rect)],
        win: Window,
        vx: i32,
        vy: i32,
    ) -> Option<Window> {
        if vx == 0 && vy == 0 {
            return None;
        }
        let (_, src) = leaves.iter().find(|(w, _)| *w == win)?;
        let src_cx = src.x as i64 + src.w as i64 / 2;
        let src_cy = src.y as i64 + src.h as i64 / 2;
        let mut best: Option<((bool, i64, i64, i64), Window)> = None;
        for &(cand, r) in leaves {
            if cand == win {
                continue;
            }
            let cx = r.x as i64 + r.w as i64 / 2;
            let cy = r.y as i64 + r.h as i64 / 2;
            let (dx, dy) = (cx - src_cx, cy - src_cy);
            let forward = dx * i64::from(vx) + dy * i64::from(vy);
            if forward <= 0 {
                continue;
            }
            let diagonal = vx != 0 && vy != 0;
            let on_diagonal =
                diagonal && dx.signum() == i64::from(vx) && dy.signum() == i64::from(vy);
            let perpendicular = (dx * i64::from(vy) - dy * i64::from(vx)).abs();
            let score = (on_diagonal, -perpendicular, -forward, -(dx * dx + dy * dy));
            if best.is_none_or(|(current, _)| score > current) {
                best = Some((score, cand));
            }
        }
        best.map(|(_, cand)| cand)
    }

    /// Fast path for a pointer-driven tiled resize. Recompute only `mi`'s tile
    /// boxes and reconfigure the windows (and their resize zones) whose
    /// geometry changed. Mapping, client lists and the work area cannot change
    /// while the pointer grab drives the resize, so `apply_layout` is wasteful
    /// at the 60 Hz frame rate.
    fn apply_layout_mon(&mut self, mi: usize) -> Result {
        for (win, r) in self.layout_mon(mi) {
            let Some(idx) = self.client_index_of(win) else {
                continue;
            };
            let (rect, _changed) = self.place_client(&self.clients[idx], r)?;
            self.clients[idx].geom = rect;
            let zones = self.clients[idx].edge_wins;
            self.place_edge_zones(zones, win, rect, false)?;
        }
        self.conn.flush()?;
        Ok(())
    }

    /// Reconcile an already managed client with a new floating decision, for
    /// example when a client publishes `_NET_WM_WINDOW_TYPE` or fixed size
    /// hints only after mapping. Returns true if its state changed.
    fn set_client_floating(&mut self, idx: usize, float: bool) -> bool {
        if self.clients[idx].pip_wallpaper {
            // PiP is always a floating wallpaper client. Late size-hint or
            // window-type changes must not move it into the tiling tree.
            return false;
        }
        if !should_apply_float_policy(
            self.clients[idx].float_override,
            float,
            self.clients[idx].floating,
        ) {
            return false;
        }
        let win = self.clients[idx].win;
        let mi = self.clients[idx].mon;
        let stack_seq = self.next_stack_seq();
        if float {
            let geom = if self.clients[idx].auto_place {
                let hints = self.clients[idx].hints;
                let parent = self.transient_geometry(self.clients[idx].transient_for, mi);
                floating_geometry(&hints, self.work(mi), parent, BORDERPX)
            } else {
                self.geometry(mi, win).unwrap_or(self.clients[idx].geom)
            };
            self.clients[idx].floating = true;
            self.clients[idx].geom = geom;
            self.clients[idx].stack_seq = stack_seq;
        } else {
            self.clients[idx].floating = false;
            self.clients[idx].stack_seq = stack_seq;
            // Windows that were floating from the start never had a tile.
            // Put one back so the layout has a box to draw them in.
            if !self.monitors[mi]
                .tree
                .as_ref()
                .is_some_and(|t| t.has_leaf(win))
            {
                let area = self.tile_area(mi);
                let tree = &mut self.monitors[mi].tree;
                *tree = Some(tree::append(tree.take(), win, area));
            }
        }
        true
    }

    fn togglefloating(&mut self) -> Result {
        let mi = self.selmon;
        let Some(sel) = self.monitors[mi].sel else {
            return Ok(());
        };
        let Some((fullscreen, floating, geom)) = self
            .clients
            .iter()
            .find(|c| c.win == sel)
            .map(|c| (c.fullscreen, c.floating, c.geom))
        else {
            return Ok(());
        };
        if fullscreen {
            return Ok(()); // don't toggle floating while fullscreen
        }
        if self
            .clients
            .iter()
            .find(|c| c.win == sel)
            .is_some_and(|c| c.pip_wallpaper)
        {
            return Ok(()); // PiP is a fixed-size, fixed-position wallpaper
        }
        let stack_seq = self.next_stack_seq();
        if floating {
            let point = Self::window_center(geom);
            if let Some(idx) = self.client_index_of(sel) {
                let c = &mut self.clients[idx];
                c.floating = false;
                c.float_override = Some(false);
                c.stack_seq = stack_seq;
            }
            // Insert where the window is currently floating, using the same
            // split-and-insert as dropping a window in tile mode. Its old leaf
            // is removed, so it does not pop back into its former tile.
            self.tile_at(sel, point)?;
        } else {
            let Some(rect) = self.geometry(mi, sel) else {
                return Ok(());
            };
            if let Some(idx) = self.client_index_of(sel) {
                let c = &mut self.clients[idx];
                c.floating = true;
                c.float_override = Some(true);
                c.stack_seq = stack_seq;
                c.geom = rect;
                // The user chose this geometry; property updates must not
                // recenter it behind their back.
                c.auto_place = false;
            }
        }
        self.arrange()
    }

    /// Whether the pointer currently sits inside `win`'s outer box. A floating
    /// overlay that spawned while a fullscreen client covers the monitor steals
    /// the selection; Super+F uses this to tell apart "pointer is on the
    /// overlay" (fullscreen it on top of the stack) from "pointer is still on
    /// the fullscreen window" (toggle that one instead).
    fn pointer_over_client(&self, win: Window) -> Result<bool> {
        let Some(c) = self
            .client_index_of(win)
            .and_then(|idx| self.clients.get(idx))
        else {
            return Ok(false);
        };
        let rect = self.geometry(c.mon, win).unwrap_or(c.geom);
        let (px, py) = self.pointer_root()?;
        Ok(rect.contains(px, py))
    }

    fn toggle_fullscreen(&mut self) -> Result {
        let mi = self.selmon;
        let Some(sel) = self.monitors[mi].sel else {
            return Ok(());
        };
        // A floating overlay (dialog, notification, ...) that spawns while a
        // fullscreen client covers the monitor steals the selection even though
        // the pointer never moved onto it. Super+F should still act on the
        // fullscreen window then, unless the pointer is actually hovering the
        // overlay: in that case the user clearly means to fullscreen it on top
        // of the stack.
        let target = if self.monitor_fullscreen(mi)
            && self
                .client_index_of(sel)
                .is_some_and(|idx| self.clients[idx].floating && !self.clients[idx].fullscreen)
            && !self.pointer_over_client(sel)?
        {
            self.fullscreen_windows(mi)
                .first()
                .map(|&(_, w)| w)
                .unwrap_or(sel)
        } else {
            sel
        };
        self.toggle_fullscreen_for(target)
    }

    fn sync_client_wm_state(&self, c: &Client) -> Result {
        let mut atoms: Vec<u32> = Vec::new();
        if c.fullscreen {
            atoms.push(self.atoms.net_wm_state_fullscreen);
        }
        if c.maximized_horz {
            atoms.push(self.atoms.net_wm_state_maximized_horz);
        }
        if c.maximized_vert {
            atoms.push(self.atoms.net_wm_state_maximized_vert);
        }
        if c.above {
            atoms.push(self.atoms.net_wm_state_above);
        }
        if c.below {
            atoms.push(self.atoms.net_wm_state_below);
        }
        if c.is_modal {
            atoms.push(self.atoms.net_wm_state_modal);
        }
        if c.demands_attention {
            atoms.push(self.atoms.net_wm_state_demands_attention);
        }
        // Hidden follows the same rule as WM_STATE: every window the WM keeps
        // unmapped is hidden, not only one iconified with Super+H.
        if self.is_iconic(c.win) {
            atoms.push(self.atoms.net_wm_state_hidden);
        }
        if c.sticky {
            atoms.push(self.atoms.net_wm_state_sticky);
        }
        if c.skip_taskbar {
            atoms.push(self.atoms.net_wm_state_skip_taskbar);
        }
        if c.skip_pager {
            atoms.push(self.atoms.net_wm_state_skip_pager);
        }
        if atoms.is_empty() {
            let _ = self.conn.delete_property(c.win, self.atoms.net_wm_state);
        } else {
            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                c.win,
                self.atoms.net_wm_state,
                AtomEnum::ATOM,
                &atoms,
            );
        }
        Ok(())
    }

    fn toggle_fullscreen_for(&mut self, win: Window) -> Result {
        let Some(idx) = self.client_index_of(win) else {
            return Ok(());
        };
        let mi = self.clients[idx].mon;
        // A fullscreen request is an explicit "on top" request, even if the
        // window was created earlier and dialogs have opened over it since.
        let stack_seq = self.next_stack_seq();
        if self.clients[idx].fullscreen {
            // exit fullscreen: restore
            let saved_geom = self.clients[idx].saved_geom.take();
            let saved_floating = self.clients[idx].saved_floating;
            self.clients[idx].fullscreen = false;
            self.clients[idx].stack_seq = stack_seq;
            self.clients[idx].floating = saved_floating;
            if let Some(g) = saved_geom {
                self.clients[idx].geom = g;
            }
            // If it was tiled before, ensure it's in tree
            if !saved_floating {
                if !self.monitors[mi]
                    .tree
                    .as_ref()
                    .is_some_and(|t| t.has_leaf(win))
                {
                    let area = self.tile_area(mi);
                    let tree = &mut self.monitors[mi].tree;
                    *tree = Some(tree::append(tree.take(), win, area));
                }
            }
            // Un-hide every floating window that was hidden by fullscreen.
            for c in self.clients.iter_mut() {
                if c.mon == mi && c.fs_hidden {
                    c.fs_hidden = false;
                }
            }
            let _ = self.sync_client_wm_state(&self.clients[idx]);
        } else {
            // enter fullscreen: keep current tiling/floating state but cover screen
            let cur_geom = self.geometry(mi, win).unwrap_or(self.clients[idx].geom);
            let was_floating = self.clients[idx].floating;
            self.clients[idx].saved_geom = Some(cur_geom);
            self.clients[idx].saved_floating = was_floating;
            self.clients[idx].fullscreen = true;
            self.clients[idx].stack_seq = stack_seq;
            // Do NOT force floating; keep layout state. Just make it cover monitor.
            let mrect = self.monitors[mi].rect;
            self.clients[idx].geom = Rect {
                x: mrect.x,
                y: mrect.y,
                w: mrect.w,
                h: mrect.h,
            };
            // Hide every floating window that was already visible on this
            // monitor when fullscreen is entered. Floating windows spawned
            // afterwards keep fs_hidden = false and stay mapped.
            let to_hide: Vec<usize> = self
                .clients
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    c.mon == mi && c.floating && !c.fullscreen && self.is_visible(c)
                })
                .map(|(i, _)| i)
                .collect();
            for i in to_hide {
                self.clients[i].fs_hidden = true;
            }
            let _ = self.sync_client_wm_state(&self.clients[idx]);
        }
        self.dock_reveal(mi);
        self.arrange()
    }

    fn view(&mut self, ui: u32) -> Result {
        self.cancel_swipe_for_layout()?;
        let mi = self.selmon;
        let old_tags = self.monitors[mi].tagset[self.monitors[mi].seltags];
        let old_has_browser = self.monitor_has_visible_browser(mi, old_tags);
        if ui & TAGMASK == old_tags {
            return Ok(());
        }
        let new_tags = if ui & TAGMASK != 0 {
            ui & TAGMASK
        } else {
            self.monitors[mi].tagset[self.monitors[mi].seltags ^ 1]
        };
        let new_has_browser = self.monitor_has_visible_browser(mi, new_tags);
        // Follow the window that owns the YouTube video so the chord goes to
        // the playing Zen window, not a non-playing browser that happens to
        // own the focus or the destination workspace. PiP is opened whenever
        // the playing browser itself leaves the screen (w1 -> w2 included),
        // and closed when it comes back into view.
        let pip_target = self.pip_browser_target(mi);
        let pip_was_visible = self.pip_target_visible_on(mi, pip_target, old_tags);
        let pip_will_be_visible = self.pip_target_visible_on(mi, pip_target, new_tags);
        yt_log!(
            "[rwm][yt] view monitor={mi} old_tags={old_tags:#x} new_tags={new_tags:#x} \
             old_has_browser={old_has_browser} new_has_browser={new_has_browser} \
             pip_target={} pip_was_visible={pip_was_visible} pip_will_be_visible={pip_will_be_visible}",
            pip_target
                .map(|w| format!("0x{w:x}"))
                .unwrap_or_else(|| "none".into())
        );
        // Leaving must be signaled before the old workspace is unmapped. The
        // close is sent only after arrange has mapped the incoming browser and
        // cleared its iconic state.
        if pip_was_visible && !pip_will_be_visible {
            self.send_browser_pip_toggle(mi, None, true, pip_target)?;
        }
        let m = &mut self.monitors[mi];
        m.seltags ^= 1;
        if ui & TAGMASK != 0 {
            m.prevtag = m.curtag;
            m.tagset[m.seltags] = ui & TAGMASK;
            m.curtag = if ui == !0 {
                0
            } else {
                ui.trailing_zeros() as usize + 1
            };
        } else {
            std::mem::swap(&mut m.prevtag, &mut m.curtag);
        }
        let showbar_changed = m.showbar != m.showbars[m.curtag];
        let tags = m.tagset[m.seltags];
        // dwm's view() publishes the new desktop before the windows are moved.
        // Workspace switches must not force the dock on screen; the empty
        // workspace still pins it open through the regular refresh path.
        self.update_current_desktop(tags)?;
        if showbar_changed {
            self.togglebar()?;
        }
        self.arrange()?;
        if !pip_was_visible && pip_will_be_visible {
            self.send_browser_pip_toggle(mi, None, false, pip_target)?;
        }
        Ok(())
    }

    fn toggleview(&mut self, ui: u32) -> Result {
        let mi = self.selmon;
        let old_tags = self.monitors[mi].tagset[self.monitors[mi].seltags];
        let old_has_browser = self.monitor_has_visible_browser(mi, old_tags);
        let prospective_tags = old_tags ^ (ui & TAGMASK);
        if prospective_tags == 0 {
            return Ok(());
        }
        let new_has_browser = self.monitor_has_visible_browser(mi, prospective_tags);
        let pip_target = self.pip_browser_target(mi);
        let pip_was_visible = self.pip_target_visible_on(mi, pip_target, old_tags);
        let pip_will_be_visible = self.pip_target_visible_on(mi, pip_target, prospective_tags);
        yt_log!(
            "[rwm][yt] toggleview monitor={mi} old_tags={old_tags:#x} prospective_tags={prospective_tags:#x} \
             old_has_browser={old_has_browser} new_has_browser={new_has_browser} \
             pip_target={} pip_was_visible={pip_was_visible} pip_will_be_visible={pip_will_be_visible}",
            pip_target
                .map(|w| format!("0x{w:x}"))
                .unwrap_or_else(|| "none".into())
        );
        // Send `out` before the old workspace is unmapped. `in` is deferred
        // until arrange has mapped the incoming browser and cleared iconic.
        if pip_was_visible && !pip_will_be_visible {
            self.send_browser_pip_toggle(mi, None, true, pip_target)?;
        }
        let showbar_changed = {
            let m = &mut self.monitors[mi];
            let newtagset = m.tagset[m.seltags] ^ (ui & TAGMASK);
            m.tagset[m.seltags] = newtagset;
            if newtagset == !0 {
                m.prevtag = m.curtag;
                m.curtag = 0;
            }
            // Same bit test as dwm's `1 << (curtag - 1)`, wrapping like x86 shifts.
            let bit = 1u32.wrapping_shl((m.curtag as u32).wrapping_sub(1));
            if newtagset & bit == 0 {
                m.prevtag = m.curtag;
                m.curtag = newtagset.trailing_zeros() as usize + 1;
            }
            m.showbar != m.showbars[m.curtag]
        };
        if showbar_changed {
            self.togglebar()?;
        }
        self.arrange()?;
        if !pip_was_visible && pip_will_be_visible {
            self.send_browser_pip_toggle(mi, None, false, pip_target)?;
        }
        Ok(())
    }

    fn tag(&mut self, ui: u32) -> Result {
        let t = ui & TAGMASK;
        let Some(sel) = self.monitors[self.selmon].sel else {
            return Ok(());
        };
        if t == 0 {
            return Ok(());
        }
        let mut changed: Option<(Window, u32)> = None;
        let mi = self.selmon;
        let old_has_browser = self.monitor_has_visible_browser(mi, self.tags_of(mi));
        let pip_target = self.pip_browser_target(mi);
        let pip_was_visible = self.pip_target_visible(mi, pip_target);
        if let Some(idx) = self.client_index_of(sel) {
            let c = &mut self.clients[idx];
            c.tags = t;
            changed = Some((c.win, c.tags));
        }
        if let Some((win, tags)) = changed {
            let _ = self.set_client_desktop(win, tags);
        }
        let new_has_browser = self.monitor_has_visible_browser(mi, self.tags_of(mi));
        let pip_is_visible = self.pip_target_visible(mi, pip_target);
        yt_log!(
            "[rwm][yt] tag monitor={mi} tags={:#x} old_has_browser={old_has_browser} \
             new_has_browser={new_has_browser} pip_target={} pip_was_visible={pip_was_visible} \
             pip_is_visible={pip_is_visible}",
            self.tags_of(mi),
            pip_target
                .map(|w| format!("0x{w:x}"))
                .unwrap_or_else(|| "none".into())
        );
        if pip_was_visible && !pip_is_visible {
            self.send_browser_pip_toggle(mi, Some(sel), true, pip_target)?;
        }
        // Reveal on the source workspace (window left) and current context.
        self.dock_reveal(mi);
        self.arrange()?;
        if !pip_was_visible && pip_is_visible {
            self.send_browser_pip_toggle(mi, Some(sel), false, pip_target)?;
        }
        Ok(())
    }

    fn toggletag(&mut self, ui: u32) -> Result {
        let Some(sel) = self.monitors[self.selmon].sel else {
            return Ok(());
        };
        let mi = self.selmon;
        let old_has_browser = self.monitor_has_visible_browser(mi, self.tags_of(mi));
        let pip_target = self.pip_browser_target(mi);
        let pip_was_visible = self.pip_target_visible(mi, pip_target);
        let mut changed: Option<(Window, u32)> = None;
        if let Some(idx) = self.client_index_of(sel) {
            let c = &mut self.clients[idx];
            let newtags = c.tags ^ (ui & TAGMASK);
            if newtags != 0 {
                c.tags = newtags;
                changed = Some((c.win, newtags));
            }
        }
        let new_has_browser = self.monitor_has_visible_browser(mi, self.tags_of(mi));
        let pip_is_visible = self.pip_target_visible(mi, pip_target);
        yt_log!(
            "[rwm][yt] toggletag monitor={mi} tags={:#x} old_has_browser={old_has_browser} \
             new_has_browser={new_has_browser} pip_target={} pip_was_visible={pip_was_visible} \
             pip_is_visible={pip_is_visible}",
            self.tags_of(mi),
            pip_target
                .map(|w| format!("0x{w:x}"))
                .unwrap_or_else(|| "none".into())
        );
        if pip_was_visible && !pip_is_visible {
            self.send_browser_pip_toggle(mi, Some(sel), true, pip_target)?;
        }
        if let Some((win, tags)) = changed {
            let _ = self.set_client_desktop(win, tags);
            self.dock_reveal(self.selmon);
            self.arrange()?;
        }
        if !pip_was_visible && pip_is_visible {
            self.send_browser_pip_toggle(mi, Some(sel), false, pip_target)?;
        }
        Ok(())
    }

    fn shiftview(&mut self, d: i32) -> Result {
        let cur = self.tags_of(self.selmon);
        let n = TAG_COUNT as i32;
        let shifted = if d > 0 {
            (cur << d) | (cur >> (n - d))
        } else {
            (cur >> -d) | (cur << (n + d))
        };
        self.view(shifted)
    }

    fn focusstack(&mut self, d: i32) -> Result {
        let mi = self.selmon;
        let Some(sel) = self.monitors[mi].sel else {
            return Ok(());
        };
        let has_fullscreen = !self.fullscreen_windows(mi).is_empty();
        // Tiled windows are unmapped behind the fullscreen stack, so Alt+Tab
        // cycles through every fullscreen window (newest first) and floating
        // overlays. Older fullscreen clients stay mapped underneath.
        let order: Vec<Window> = if has_fullscreen {
            self.clients
                .iter()
                .filter(|c| {
                    c.mon == mi
                        && !c.pip_wallpaper
                        && self.is_visible(c)
                        && (c.fullscreen || c.floating)
                })
                .map(|c| c.win)
                .collect()
        } else {
            self.stack_order(mi)
        };
        if order.is_empty() {
            return Ok(());
        }
        let next = match order.iter().position(|&w| w == sel) {
            Some(idx) if d > 0 => (idx + 1) % order.len(),
            Some(idx) => (idx + order.len() - 1) % order.len(),
            // The current selection is hidden behind fullscreen (e.g. a tiled
            // window selected before fullscreen was entered): start at the top.
            None if d > 0 => 0,
            None => order.len() - 1,
        };
        let c = order[next];
        self.monitors[mi].sel = Some(c);
        if has_fullscreen {
            // Bring the selected floating window back if it was hidden by
            // fullscreen. It stays mapped from now on until fullscreen exits.
            if let Some(idx) = self.client_index_of(c) {
                if self.clients[idx].fs_hidden {
                    self.clients[idx].fs_hidden = false;
                }
            }
            // Re-run the fullscreen map/stack gate so an overlay picked with
            // Alt+Tab gets raised. Tiled windows are never in `order` here and
            // stay unmapped behind the fullscreen stack.
            self.apply_layout()?;
        }
        self.focus()?;
        // Warping generates a synthetic crossing. When another floating
        // window covers the target's centre, that crossing used to reselect
        // the covering window and undo this explicit focus. Hold the Alt+Tab
        // selection briefly; normal focus-follows-mouse resumes afterwards.
        self.focus_hold_until = Instant::now() + Duration::from_millis(120);
        if let Some(r) = self.geometry(mi, c) {
            self.conn
                .warp_pointer(NONE, c, 0, 0, 0, 0, (r.w / 2) as i16, (r.h / 2) as i16)?;
        }
        self.conn.flush()?;
        Ok(())
    }

    fn movestack(&mut self, d: i32) -> Result {
        let mi = self.selmon;
        let Some(sel) = self.monitors[mi].sel else {
            return Ok(());
        };
        let order = self.tiled_order(mi);
        let (Some(idx), n) = (order.iter().position(|&w| w == sel), order.len()) else {
            return Ok(());
        };
        if n < 2 {
            return Ok(());
        }
        let target = if d > 0 {
            (idx + 1) % n
        } else {
            (idx + n - 1) % n
        };
        let c = order[target];
        let sel_pos = self.client_index_of(sel);
        let c_pos = self.client_index_of(c);
        if let (Some(a), Some(b)) = (sel_pos, c_pos) {
            self.clients.swap(a, b);
            self.rebuild_client_index();
        }
        if let Some(t) = self.monitors[mi].tree.as_mut() {
            t.swap(sel, c);
        }
        self.dock_reveal(mi);
        self.arrange()
    }

    fn zoom(&mut self) -> Result {
        let mi = self.selmon;
        let Some(sel) = self.monitors[mi].sel else {
            return Ok(());
        };
        if self
            .client_index_of(sel)
            .is_some_and(|idx| self.clients[idx].floating)
        {
            return Ok(());
        }
        let order = self.tiled_order(mi);
        let Some(&first) = order.first() else {
            return Ok(());
        };
        let c = if sel == first {
            match order.get(1) {
                Some(&next) => next,
                None => return Ok(()),
            }
        } else {
            sel
        };
        if let Some(i) = self.client_index_of(c) {
            let client = self.clients.remove(i);
            self.clients.insert(0, client);
            self.rebuild_client_index();
        }
        let master = self.layout_mon(mi).first().map(|(w, _)| *w);
        if let (Some(master), Some(t)) = (master, self.monitors[mi].tree.as_mut())
            && master != c
        {
            t.swap(c, master);
        }
        self.monitors[mi].sel = Some(c);
        self.arrange()
    }

    fn supports_delete(&self, win: Window) -> bool {
        self.conn
            .get_property(false, win, self.atoms.wm_protocols, AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| {
                r.value32()
                    .map(|mut it| it.any(|a| a == self.atoms.wm_delete))
            })
            .unwrap_or(false)
    }

    fn supports_take_focus(&self, win: Window) -> bool {
        self.conn
            .get_property(false, win, self.atoms.wm_protocols, AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| {
                r.value32()
                    .map(|mut it| it.any(|a| a == self.atoms.wm_take_focus))
            })
            .unwrap_or(false)
    }

    fn killclient(&self) -> Result {
        let Some(sel) = self.monitors[self.selmon].sel else {
            return Ok(());
        };
        if self.supports_delete(sel) {
            let ev = ClientMessageEvent::new(
                32,
                sel,
                self.atoms.wm_protocols,
                [self.atoms.wm_delete, CURRENT_TIME, 0, 0, 0],
            );
            self.conn.send_event(false, sel, EventMask::NO_EVENT, ev)?;
        } else {
            self.conn.kill_client(sel)?;
        }
        self.conn.flush()?;
        Ok(())
    }

    fn forcekillclient(&self) -> Result {
        let Some(sel) = self.monitors[self.selmon].sel else {
            return Ok(());
        };
        self.conn.kill_client(sel)?;
        self.conn.flush()?;
        Ok(())
    }

    fn dirtomon(&self, d: i32) -> usize {
        let n = self.monitors.len();
        if d > 0 {
            (self.selmon + 1) % n
        } else {
            (self.selmon + n - 1) % n
        }
    }

    fn focusmon(&mut self, d: i32) -> Result {
        if self.monitors.len() < 2 {
            return Ok(());
        }
        let m = self.dirtomon(d);
        if m == self.selmon {
            return Ok(());
        }
        self.selmon = m;
        self.ensure_sel(m);
        self.focus()
    }

    fn tagmon(&mut self, d: i32) -> Result {
        let Some(sel) = self.monitors[self.selmon].sel else {
            return Ok(());
        };
        if self.monitors.len() < 2 {
            return Ok(());
        }
        let target = self.dirtomon(d);
        self.sendmon(sel, target)
    }

    fn sendmon(&mut self, win: Window, target: usize) -> Result {
        let Some(ci) = self.client_index_of(win) else {
            return Ok(());
        };
        let from = self.clients[ci].mon;
        let m = &mut self.monitors[from];
        m.tree = m.tree.take().and_then(|t| t.remove(win));
        if m.sel == Some(win) {
            m.sel = None;
        }

        let area = self.tile_area(target);
        let tags = self.tags_of(target);
        {
            let t = &mut self.monitors[target];
            t.tree = Some(tree::append(t.tree.take(), win, area));
        }
        self.clients[ci].mon = target;
        self.clients[ci].tags = tags;
        let _ = self.set_client_desktop(win, tags);
        let _ = self.set_rwm_monitor(win, target);
        self.dock_reveal(from);
        self.dock_reveal(target);
        self.arrange()
    }

    fn togglebar(&mut self) -> Result {
        let m = &mut self.monitors[self.selmon];
        m.showbar = !m.showbar;
        m.showbars[m.curtag] = m.showbar;
        self.arrange()
    }

    /// dwm's `setgaps()`: sets the selected monitor's gaps, clamped at zero.
    fn setgaps(&mut self, oh: i32, ov: i32, ih: i32, iv: i32) -> Result {
        self.monitors[self.selmon].gaps = Gaps {
            oh: oh.max(0),
            ov: ov.max(0),
            ih: ih.max(0),
            iv: iv.max(0),
        };
        self.arrange()
    }

    fn togglegaps(&mut self) -> Result {
        self.gaps_enabled = !self.gaps_enabled;
        self.arrange()
    }

    fn defaultgaps(&mut self) -> Result {
        self.setgaps(
            config::GAPPOH,
            config::GAPPOV,
            config::GAPPIH,
            config::GAPPIV,
        )
    }

    fn incrgaps(&mut self, scope: GapScope, d: i32) -> Result {
        let g = self.monitors[self.selmon].gaps;
        let (mut oh, mut ov, mut ih, mut iv) = (g.oh, g.ov, g.ih, g.iv);
        match scope {
            GapScope::All => {
                oh += d;
                ov += d;
                ih += d;
                iv += d;
            }
            GapScope::Inner => {
                ih += d;
                iv += d;
            }
            GapScope::Outer => {
                oh += d;
                ov += d;
            }
            GapScope::InnerH => ih += d,
            GapScope::InnerV => iv += d,
            GapScope::OuterH => oh += d,
            GapScope::OuterV => ov += d,
        }
        self.setgaps(oh, ov, ih, iv)
    }

    /// dwm's `cleanup()`: release modal grabs, all bar windows and colormaps.
    /// `main` calls this before `exec()` on restart, since an exec skips Drop.
    pub fn shutdown(&mut self) {
        // C dwm cancels a live slide before releasing the libinput context.
        if self.swipe.active {
            let _ = self.finish_swipe(true);
        }
        self.touchpad_device = None;
        self.touchpad_input = None;
        // Restart uses exec(), which skips Drop, so release the idle guard here
        // as well as in Drop before the process goes away.
        self.dim.release();
        if self.finder.is_active() {
            self.finder.close();
        }
        if self.finder_grabbed {
            self.finder_grabbed = false;
            let _ = self.conn.ungrab_keyboard(CURRENT_TIME);
            let _ = self.conn.ungrab_pointer(CURRENT_TIME);
        }
        if self.clipboard.is_active() {
            self.clipboard.close();
        }
        if self.clipboard_grabbed {
            self.clipboard_grabbed = false;
            let _ = self.conn.ungrab_keyboard(CURRENT_TIME);
            let _ = self.conn.ungrab_pointer(CURRENT_TIME);
        }
        self.clipboard.flush();
        let _ = self
            .conn
            .set_input_focus(InputFocus::PARENT, self.root, CURRENT_TIME);
        for m in &self.monitors {
            let windows = [
                m.barwin,
                m.bartitlewin,
                m.barcenterwin,
                m.barclockwin,
                m.barkbwin,
                m.barrightwin,
                m.mpris_markerwin,
                m.finder_markerwin,
                m.dock.trigger,
                m.dock.bg,
                m.dock.icons,
            ];
            for win in windows.into_iter().filter(|w| *w != 0) {
                let _ = self.conn.unmap_window(win);
                let _ = self.conn.destroy_window(win);
            }
            if m.colormap != 0 {
                let _ = self.conn.free_colormap(m.colormap);
            }
        }
        if self.finder_argb_colormap != 0 {
            let _ = self.conn.free_colormap(self.finder_argb_colormap);
            self.finder_argb_colormap = 0;
        }
        self.tray.destroy(&self.conn);
        let _ = self.conn.flush();
    }
}

impl Drop for Wm {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_(w: u32, h: u32) -> Rect {
        Rect { x: 10, y: 20, w, h }
    }

    #[test]
    fn touchpad_swipe_wraps_adjacent_tag_indices() {
        // Forward from tag 1 crosses to the last tag; backward from the last
        // tag wraps to tag 1, exactly like C's modulo arithmetic.
        assert_eq!(wrap_tag(0 - 1), TAG_COUNT as usize - 1);
        assert_eq!(wrap_tag(TAG_COUNT as i32 - 1 + 1), 0);
        assert_eq!(wrap_tag(2 - 1), 1);
        assert_eq!(wrap_tag(2 + 1), 3);
    }

    #[test]
    fn held_window_keys_combine_and_ignore_repeat() {
        let mut held = WindowKeyState::new();
        assert!(held.add(1, Direction::Top, WindowKeyMode::Move));
        // X auto-repeat sends another press for the same keycode while it is
        // held; it must not add a second direction or restart the first step.
        assert!(!held.add(1, Direction::Top, WindowKeyMode::Move));
        assert!(held.add(2, Direction::Right, WindowKeyMode::Move));
        assert_eq!(held.move_vector(), (1, -1));
        assert!(held.directions(WindowKeyMode::Resize(1)).is_empty());

        held.retain_down(|code| code != 1);
        assert_eq!(held.move_vector(), (1, 0));
        held.retain_down(|_| false);
        assert!(!held.is_active());
    }

    #[test]
    fn keyboard_move_picks_the_tile_on_that_side() {
        let leaves = [
            (
                1,
                Rect {
                    x: 0,
                    y: 0,
                    w: 100,
                    h: 100,
                },
            ),
            (
                2,
                Rect {
                    x: 100,
                    y: 0,
                    w: 100,
                    h: 100,
                },
            ),
            (
                3,
                Rect {
                    x: 0,
                    y: 100,
                    w: 100,
                    h: 100,
                },
            ),
            (
                4,
                Rect {
                    x: 100,
                    y: 100,
                    w: 100,
                    h: 100,
                },
            ),
        ];
        assert_eq!(Wm::neighbor_in_vector(&leaves, 1, 1, 0), Some(2));
        assert_eq!(Wm::neighbor_in_vector(&leaves, 1, 0, 1), Some(3));
        assert_eq!(Wm::neighbor_in_vector(&leaves, 1, -1, 0), None);
        assert_eq!(Wm::neighbor_in_vector(&leaves, 1, 0, -1), None);
        assert_eq!(Wm::neighbor_in_vector(&leaves, 4, -1, 0), Some(3));
        assert_eq!(Wm::neighbor_in_vector(&leaves, 4, 0, -1), Some(2));
        assert_eq!(Wm::neighbor_in_vector(&leaves, 4, 1, 0), None);
        assert_eq!(Wm::neighbor_in_vector(&leaves, 4, 0, 1), None);
        assert_eq!(Wm::neighbor_in_vector(&leaves, 3, 1, -1), Some(2));
        assert_eq!(Wm::neighbor_in_vector(&leaves, 2, -1, 1), Some(3));
    }

    #[test]
    fn touchpad_swipe_progress_uses_andwm_formula() {
        assert_eq!(swipe_progress_px(1, 100.0, 1000, 100.0), 200.0);
        assert_eq!(swipe_progress_px(-1, 100.0, 1000, 100.0), -200.0);
        assert_eq!(swipe_progress_px(1, 100.0, 1000, 0.0), 0.0);

        let clamped = swipe_progress_px(1, 500.0, 1000, 100.0).clamp(0.0, 1000.0);
        assert_eq!(clamped, 1000.0);
        assert!(clamped >= 1000.0 * 0.50);
    }

    #[test]
    fn clock_animation_uses_60fps_deadline_without_finder() {
        let now = Instant::now();
        let status_next = now + Duration::from_secs(1);

        let animated = Wm::bar_next_tick(
            now,
            status_next,
            true,
            false,
            false,
            false,
            false,
            false,
            now,
            None,
            None,
            false,
        );
        assert_eq!(animated, now + BAR_TICK);
        assert_eq!(BAR_TICK, Duration::from_micros(16_667));

        let idle = Wm::bar_next_tick(
            now,
            status_next,
            false,
            false,
            false,
            false,
            false,
            false,
            now,
            None,
            None,
            false,
        );
        assert_eq!(idle, now + IDLE_POLL);

        let finder_next = now + Duration::from_millis(10);
        let finder = Wm::bar_next_tick(
            now,
            status_next,
            true,
            true,
            false,
            false,
            false,
            false,
            now,
            Some(finder_next),
            None,
            false,
        );
        assert_eq!(finder, finder_next);

        let notification = Wm::bar_next_tick(
            now,
            status_next,
            true,
            false,
            false,
            true,
            false,
            false,
            now,
            None,
            None,
            false,
        );
        assert_eq!(notification, now + IDLE_POLL);

        let osd = Wm::bar_next_tick(
            now,
            status_next,
            true,
            false,
            false,
            false,
            true,
            false,
            now,
            None,
            None,
            false,
        );
        assert_eq!(osd, now + IDLE_POLL);
    }

    #[test]
    fn fullscreen_idle_stops_the_60fps_bar_tick() {
        let now = Instant::now();
        let status_next = now + Duration::from_millis(1);
        let finder_next = now + Duration::from_millis(1);

        // Even every other animation source is due: a fullscreen pointer wins,
        // so the main loop wakes only at the slow housekeeping cadence.
        let idle = Wm::bar_next_tick(
            now,
            status_next,
            true,
            false,
            false,
            false,
            false,
            true,
            now,
            Some(finder_next),
            None,
            true,
        );
        assert_eq!(idle, now + FULLSCREEN_IDLE_POLL);
        assert!(FULLSCREEN_IDLE_POLL > BAR_TICK * 10);
    }

    #[test]
    fn adaptive_gain_targets_rms_and_smooths_in_log_space() {
        let rms = 0.008;
        let desired = config::CLOCK_RMS_TARGET / rms;
        let alpha = 1.0 - (-1.0_f32).exp(); // one time constant
        let expected = (desired.ln() * alpha).exp();
        let gained = Wm::adaptive_gain(1.0, rms, config::CLOCK_GAIN_ADAPT_SECS);
        assert!((gained - expected).abs() < 1e-4);
        assert!(gained > 1.0 && gained < desired);

        // Given enough time it settles at the gain that hits the target RMS.
        let settled = Wm::adaptive_gain(gained, rms, 10.0);
        assert!((settled - desired).abs() < 0.01);
    }

    #[test]
    fn adaptive_gain_holds_near_silence_and_is_bounded() {
        let held = Wm::adaptive_gain(7.5, config::CLOCK_RMS_GATE / 2.0, 1.0);
        assert!((held - 7.5).abs() < 1e-4);

        let quiet = Wm::adaptive_gain(1.0, 0.0009, 1.0);
        assert!(quiet > 1.0 && quiet <= config::CLOCK_GAIN_MAX);
        let loud = Wm::adaptive_gain(1.0, 1.0, 1.0);
        assert!(loud >= config::CLOCK_GAIN_MIN && loud < 1.0);
    }

    #[test]
    fn adaptive_gain_equalizes_quiet_and_loud_sources() {
        let mut quiet = 1.0;
        let mut loud = 1.0;
        for _ in 0..600 {
            quiet = Wm::adaptive_gain(quiet, 0.01, BAR_TICK.as_secs_f32());
            loud = Wm::adaptive_gain(loud, 0.5, BAR_TICK.as_secs_f32());
        }
        assert!((0.01 * quiet - config::CLOCK_RMS_TARGET).abs() < 0.001);
        assert!((0.5 * loud - config::CLOCK_RMS_TARGET).abs() < 0.001);
    }

    #[test]
    fn clock_extra_maps_dbfs_to_quantized_pixels() {
        assert_eq!(Wm::clock_extra_from_rms(0.0), 0);
        assert_eq!(Wm::clock_extra_from_rms(0.001), 0); // below the meter floor
        assert_eq!(Wm::clock_extra_from_rms(1.0), config::CLOCK_ANIM_EXTRA);

        let target = Wm::clock_extra_from_rms(config::CLOCK_RMS_TARGET);
        assert!(target > 0 && target < config::CLOCK_ANIM_EXTRA);
        assert_eq!(target % config::CLOCK_ANIM_STEP, 0);

        // Expansion must spread quiet and loud levels across the meter rather
        // than keep them bunched near one width.
        let quiet = Wm::clock_extra_from_rms(0.02);
        let loud = Wm::clock_extra_from_rms(0.3);
        assert!(quiet < config::CLOCK_ANIM_EXTRA / 2);
        assert!(loud > quiet + config::CLOCK_ANIM_EXTRA / 2);
    }

    #[test]
    fn clock_follows_the_right_bar_when_the_tray_takes_space() {
        let title_right = 200;
        let cw = 100;
        let right_bar = 1592; // 1920 - outer gap - right bar width
        let plain = centered_bar_x(title_right, right_bar, cw, cw).unwrap();
        assert_eq!(plain + cw / 2, title_right + (right_bar - title_right) / 2);

        // A docked tray pushes the right bar left by its width plus the gap.
        let tray = 60 + BARGAP;
        let with_tray = centered_bar_x(title_right, right_bar - tray, cw, cw).unwrap();
        assert_eq!(
            with_tray + cw / 2,
            title_right + (right_bar - tray - title_right) / 2
        );
        assert_eq!(plain - with_tray, tray / 2);
    }

    #[test]
    fn animated_clock_grows_around_the_same_center() {
        let cw = 100;
        let grown = cw + 60;
        let normal_x = centered_bar_x(200, 1000, cw, cw).unwrap();
        let grown_x = centered_bar_x(200, 1000, cw, grown).unwrap();
        assert_eq!(normal_x + cw / 2, grown_x + grown / 2);
    }

    #[test]
    fn stereo_growth_moves_the_visualizer_around_the_fixed_clock() {
        let (left, right, cw) = (200, 1000, 100);
        let base = centered_bar_x(left, right, cw, cw).unwrap();
        let text_center = base + cw / 2;

        // Left-only audio: the visualizer grows left by the full extra, not
        // half. The separate text clock window stays at `base`.
        let (left_x, left_w) = clock_bar_rect(left, right, cw, 40, 0).unwrap();
        assert_eq!(left_x, base - 40);
        assert_eq!(left_w, cw + 40);
        assert_eq!(left_x + 40, base);
        assert_eq!(left_x + left_w, base + cw);
        assert_eq!(base + cw / 2, text_center);

        // Right-only audio: the left edge stays put and only the width grows.
        let (right_x, right_w) = clock_bar_rect(left, right, cw, 0, 40).unwrap();
        assert_eq!(right_x, base);
        assert_eq!(right_w, cw + 40);
        assert_eq!(right_x, base);

        // Both sides grow outwards from the fixed base clock.
        let (both_x, both_w) = clock_bar_rect(left, right, cw, 20, 30).unwrap();
        assert_eq!(both_x, base - 20);
        assert_eq!(both_w, cw + 50);
        assert_eq!(both_x + 20, base);
    }

    #[test]
    fn clock_text_roll_eases_out_and_finishes() {
        let start = Instant::now();
        let roll = ClockTextRoll {
            from: "19:21".to_owned(),
            started: start,
        };
        assert_eq!(roll.frame(start), 0);
        assert!(!roll.done(start));

        let mid = start + Duration::from_millis(config::CLOCK_TEXT_ROLL_MS / 2);
        let eased = roll.progress(mid);
        // The cubic ease-out is past halfway at the midpoint of the duration.
        assert!(eased > 0.5 && eased < 1.0);
        assert!(!roll.done(mid));

        let end = start + Duration::from_millis(config::CLOCK_TEXT_ROLL_MS);
        assert_eq!(roll.progress(end), 1.0);
        assert_eq!(roll.frame(end), 255);
        assert!(roll.done(end));
    }

    #[test]
    fn clock_is_hidden_when_the_bar_gap_cannot_hold_its_reserve() {
        let cw = 100;
        assert_eq!(centered_bar_x(200, 200 + cw + 2 * BARGAP - 1, cw, cw), None);
        assert!(centered_bar_x(200, 200 + cw + 2 * BARGAP, cw, cw).is_some());
    }

    #[test]
    fn map_allowed_shows_only_fullscreen_windows() {
        // No fullscreen client: every visible window may map.
        assert!(Wm::map_allowed(1, false, false, false, None));
        assert!(Wm::map_allowed(2, true, false, false, None));
        // With a fullscreen stack, all fullscreen clients stay mapped (the
        // newest one is the owner). Tiled and floating windows do not.
        assert!(Wm::map_allowed(1, false, true, false, Some(1)));
        assert!(Wm::map_allowed(2, false, true, false, Some(1)));
        assert!(!Wm::map_allowed(2, true, false, false, Some(1)));
        assert!(!Wm::map_allowed(2, false, false, false, Some(1)));
        // fs_hidden no longer changes fullscreen isolation: every non-fullscreen
        // window stays unmapped until fullscreen ends.
        assert!(!Wm::map_allowed(2, true, false, true, Some(1)));
    }

    #[test]
    fn own_unmaps_are_not_mistaken_for_a_client_withdraw() {
        let mut state = MapTracking {
            mapped: true,
            ..Default::default()
        };
        assert!(state.unmap());
        assert!(!state.consume_unmap());
        assert_eq!(state.pending_unmaps, 0);
        // Unmapping an already unmapped client sends no event, so it must not
        // leave a marker that would swallow a later real withdraw.
        assert!(!state.unmap());
        assert_eq!(state.pending_unmaps, 0);
    }

    #[test]
    fn unmap_notify_in_flight_when_we_remap_still_belongs_to_us() {
        let mut state = MapTracking {
            mapped: true,
            ..Default::default()
        };
        assert!(state.unmap());
        state.map(); // a second arrange before the UnmapNotify was read
        assert!(!state.consume_unmap());
        assert!(state.mapped);
        // A genuine withdraw after that is still recognized.
        assert!(state.consume_unmap());
        assert!(!state.mapped);
    }

    #[test]
    fn client_withdraw_is_recognized_and_not_reported_twice() {
        let mut state = MapTracking {
            mapped: true,
            ..Default::default()
        };
        assert!(state.consume_unmap());
        assert!(!state.mapped);
        assert!(!state.consume_unmap());
    }

    #[test]
    fn synthetic_withdraw_does_not_consume_our_unmap() {
        let mut state = MapTracking {
            mapped: true,
            ..Default::default()
        };
        assert!(state.unmap()); // rwm hid the window for a tag switch
        state.withdraw(); // client withdrew while already unmapped
        assert!(!state.mapped);
        assert_eq!(state.pending_unmaps, 1);
        // The real UnmapNotify from our own request is still in the queue and
        // must be attributed to us, not mistaken for another client withdraw.
        assert!(!state.consume_unmap());
        assert_eq!(state.pending_unmaps, 0);
    }

    #[test]
    fn size_hints_enforce_minimum() {
        let hints = SizeHints {
            min_w: 200,
            min_h: 100,
            base_w: 200,
            base_h: 100,
            ..Default::default()
        };
        let got = constrain_size(&hints, box_(110, 70), 2, 0);
        assert_eq!((got.w, got.h), (204, 104));
        assert_eq!((got.x, got.y), (10, 20));
    }

    #[test]
    fn size_hints_apply_base_and_increment() {
        let hints = SizeHints {
            base_w: 10,
            base_h: 20,
            inc_w: 10,
            inc_h: 10,
            ..Default::default()
        };
        let got = constrain_size(&hints, box_(123, 133), 0, 0);
        assert_eq!((got.w, got.h), (120, 130));
    }

    #[test]
    fn size_hints_enforce_maximum() {
        let hints = SizeHints {
            max_w: 300,
            max_h: 200,
            ..Default::default()
        };
        let got = constrain_size(&hints, box_(500, 500), 0, 0);
        assert_eq!((got.w, got.h), (300, 200));
    }

    #[test]
    fn fixed_size_hints_mean_equal_positive_min_and_max() {
        let fixed = SizeHints {
            min_w: 300,
            min_h: 350,
            max_w: 300,
            max_h: 350,
            ..Default::default()
        };
        assert!(policy_has_fixed_size(fixed.min_w, fixed.min_h, fixed.max_w, fixed.max_h));
        assert!(!policy_has_fixed_size(0, 350, 0, 350));
        assert!(!policy_has_fixed_size(300, 350, 600, 350));
        // Zero means "unspecified" in ICCCM, not a fixed size.
        assert!(!policy_has_fixed_size(0, 0, 0, 0));
    }

    #[test]
    fn manual_float_toggle_outranks_automatic_policy_updates() {
        // No manual choice: an automatic policy change is applied, a no-op is not.
        assert!(should_apply_float_policy(None, true, false));
        assert!(should_apply_float_policy(None, false, true));
        assert!(!should_apply_float_policy(None, true, true));
        assert!(!should_apply_float_policy(None, false, false));

        // The user pressed Super+W: later WM_NORMAL_HINTS / _NET_WM_STATE
        // notifications must not flip the window back, in either direction.
        assert!(!should_apply_float_policy(Some(true), false, true));
        assert!(!should_apply_float_policy(Some(false), true, false));
    }

    #[test]
    fn fixed_size_normal_window_wants_floating_without_any_app_rule() {
        let fixed = SizeHints {
            min_w: 300,
            min_h: 350,
            max_w: 300,
            max_h: 350,
            ..Default::default()
        };
        assert!(wants_floating(WinType::Normal, None, false, &fixed));
        // A normal window with only a minimum stays tiled.
        assert!(!wants_floating(
            WinType::Normal,
            None,
            false,
            &SizeHints {
                min_w: 940,
                min_h: 500,
                ..Default::default()
            }
        ));
    }

    #[test]
    fn fixed_size_floating_window_uses_its_hinted_size_and_position() {
        let hints = SizeHints {
            min_w: 300,
            min_h: 350,
            max_w: 300,
            max_h: 350,
            base_w: 300,
            base_h: 350,
            requested_size: Some((300, 350)),
            requested_pos: Some((810, 209)),
            ..Default::default()
        };
        let geom = floating_geometry(&hints, work_area(), None, BORDERPX);
        assert_eq!(
            geom,
            Rect {
                x: 810,
                y: 209,
                w: 304,
                h: 354
            }
        );
    }

    #[test]
    fn drag_geom_keeps_grab_offset_and_size_instead_of_centering_on_pointer() {
        let start = Rect {
            x: 100,
            y: 200,
            w: 1000,
            h: 500,
        };
        let (ox, oy) = (300, 120); // grabbed at (400, 320)

        // First motion without moving the pointer: no jump and no resize.
        assert_eq!(Wm::drag_geom((400, 320), (ox, oy), start), start);
        // Moving the pointer moves the top-left by the same amount, size intact.
        assert_eq!(
            Wm::drag_geom((700, 520), (ox, oy), start),
            Rect {
                x: 400,
                y: 400,
                w: 1000,
                h: 500
            }
        );
    }

    fn work_area() -> Rect {
        Rect {
            x: 0,
            y: 30,
            w: 1920,
            h: 1050,
        }
    }

    #[test]
    fn dialog_centers_in_work_area_below_the_bar() {
        let geom = floating_geometry(&SizeHints::default(), work_area(), None, BORDERPX);
        assert_eq!(
            geom,
            Rect {
                x: 658,
                y: 353,
                w: 604,
                h: 404
            }
        );
    }

    #[test]
    fn dialog_uses_its_own_base_size_instead_of_a_fixed_600x400() {
        let hints = SizeHints {
            min_w: 400,
            min_h: 300,
            base_w: 400,
            base_h: 300,
            ..Default::default()
        };
        let geom = floating_geometry(&hints, work_area(), None, BORDERPX);
        assert_eq!((geom.w, geom.h), (404, 304));
        assert_eq!((geom.x, geom.y), (758, 403));
    }

    #[test]
    fn requested_position_and_gravity_are_honored_and_clamped() {
        let hints = SizeHints {
            min_w: 400,
            min_h: 300,
            base_w: 400,
            base_h: 300,
            requested_pos: Some((1800, 100)),
            gravity: Some(Gravity::NORTH_EAST),
            ..Default::default()
        };
        // NorthEastGravity means x points at the right edge of the window.
        let geom = floating_geometry(&hints, work_area(), None, BORDERPX);
        assert_eq!((geom.x, geom.y), (1396, 100));

        let offscreen = SizeHints {
            requested_pos: Some((-100, -100)),
            requested_size: Some((800, 600)),
            user_position: true, // a user choice is clamped, a program one centers
            ..Default::default()
        };
        let geom = floating_geometry(&offscreen, work_area(), None, BORDERPX);
        assert_eq!((geom.x, geom.y), (0, 30));
    }

    #[test]
    fn placeholder_program_position_does_not_defeat_centering() {
        let hints = SizeHints {
            requested_pos: Some((0, 0)),
            user_position: false,
            ..Default::default()
        };
        let geom = floating_geometry(&hints, work_area(), None, BORDERPX);
        assert_eq!((geom.x, geom.y), (658, 353));

        let explicit = SizeHints {
            user_position: true,
            ..hints
        };
        let geom = floating_geometry(&explicit, work_area(), None, BORDERPX);
        assert_eq!((geom.x, geom.y), (0, 30));
    }

    #[test]
    fn program_position_from_another_monitor_centers_on_the_assigned_monitor() {
        // HDMI-1 starts at y=768. The updater asked for 810,209, which is the
        // center of eDP-1 at 277x0; it must not be clamped to HDMI's top edge.
        let area = Rect {
            x: 0,
            y: 812,
            w: 1920,
            h: 1036,
        };
        let hints = SizeHints {
            min_w: 300,
            min_h: 350,
            max_w: 300,
            max_h: 350,
            base_w: 300,
            base_h: 350,
            requested_size: Some((300, 350)),
            requested_pos: Some((810, 209)),
            ..Default::default()
        };
        let geom = floating_geometry(&hints, area, None, BORDERPX);
        assert_eq!(
            geom,
            Rect {
                x: 808,
                y: 1153,
                w: 304,
                h: 354
            }
        );
    }

    #[test]
    fn program_position_on_the_assigned_monitor_is_still_honored() {
        let hints = SizeHints {
            requested_pos: Some((400, 400)),
            ..Default::default()
        };
        let geom = floating_geometry(&hints, work_area(), None, BORDERPX);
        assert_eq!((geom.x, geom.y), (400, 400));
    }

    #[test]
    fn user_position_outside_the_work_area_is_honored_and_clamped() {
        let hints = SizeHints {
            requested_pos: Some((810, 10)),
            user_position: true,
            ..Default::default()
        };
        let geom = floating_geometry(&hints, work_area(), None, BORDERPX);
        assert_eq!((geom.x, geom.y), (810, 30));
    }

    #[test]
    fn transient_dialog_centers_on_its_parent() {
        let parent = Rect {
            x: 200,
            y: 100,
            w: 1000,
            h: 800,
        };
        let geom = floating_geometry(&SizeHints::default(), work_area(), Some(parent), BORDERPX);
        assert_eq!((geom.x, geom.y), (398, 298));
    }

    #[test]
    fn requested_size_is_rounded_to_the_size_increment() {
        let hints = SizeHints {
            base_w: 100,
            base_h: 100,
            inc_w: 50,
            inc_h: 50,
            requested_size: Some((230, 230)),
            ..Default::default()
        };
        let geom = floating_geometry(&hints, work_area(), None, BORDERPX);
        assert_eq!((geom.w, geom.h), (204, 204));
    }

    #[test]
    fn nearest_tile_picks_closest_box_in_a_gap() {
        let leaves = [
            (
                1,
                Rect {
                    x: 0,
                    y: 0,
                    w: 400,
                    h: 500,
                },
            ),
            (
                2,
                Rect {
                    x: 420,
                    y: 0,
                    w: 400,
                    h: 500,
                },
            ),
        ];
        assert_eq!(
            Wm::nearest_tile(&leaves, (410, 250)).map(|(w, _)| *w),
            Some(1)
        );
        assert_eq!(
            Wm::nearest_tile(&leaves, (425, 250)).map(|(w, _)| *w),
            Some(2)
        );
    }

    /// Simulate what `update_bar_pos` does for a single monitor, returning
    /// the resulting `wy` / `wh` / `by` values.  Used to verify that the
    /// workarea computed in `work_area_for_monitor` matches the tiled region.
    fn simulate_bar_pos(
        rect: Rect,
        bar_h: i32,
        gaps_oh: i32,
        floating: bool,
        topbar: bool,
        showbar: bool,
    ) -> (i32, i32, i32) {
        let mut wy = rect.y;
        let mut wh = rect.h as i32;
        let mut by = 0i32;
        if showbar {
            if floating {
                wh = wh - (gaps_oh + bar_h);
                by = if topbar {
                    wy + gaps_oh
                } else {
                    wy + wh
                };
            } else {
                wh = wh - bar_h;
                by = if topbar { wy } else { wy + wh };
            }
            if topbar {
                wy += if floating { bar_h + gaps_oh } else { bar_h };
            }
        } else {
            by = -bar_h - gaps_oh;
        }
        (wy, wh, by)
    }

    /// Floatbar topbar: bar sits at `y = gaps.oh`, tiling starts at
    /// `y = gaps.oh + bar_h`.  Workarea y must equal that tiling start.
    #[test]
    fn workarea_floatbar_topbar_starts_after_bar_with_gap() {
        let rect = Rect { x: 0, y: 0, w: 1366, h: 768 };
        let bar_h = 38;
        let gaps_oh = 14;
        let (wy, wh, by) = simulate_bar_pos(rect, bar_h, gaps_oh, true, true, true);
        // Bar top is at `by`, bar bottom is at `by + bar_h`.
        let bar_bottom = by + bar_h;
        // Workarea y should equal the tiling start, which is the bar bottom.
        assert_eq!(wy, bar_bottom, "workarea y must equal bar bottom");
        assert_eq!(by, 14, "bar top should be at gaps.oh (14)");
        assert_eq!(wy, 52, "tiling start should be at 14 + 38 = 52");
        assert_eq!(wh, 716, "workarea height should be 768 - 14 - 38 = 716");
    }

    /// Fixed topbar: bar is flush with screen top, tiling starts at `bar_h`.
    #[test]
    fn workarea_fixed_topbar_starts_after_bar_height() {
        let rect = Rect { x: 0, y: 0, w: 1366, h: 768 };
        let bar_h = 38;
        let gaps_oh = 14;
        let (wy, wh, by) = simulate_bar_pos(rect, bar_h, gaps_oh, false, true, true);
        assert_eq!(by, 0, "fixed bar top is at screen top");
        assert_eq!(wy, 38, "tiling start at bar height");
        assert_eq!(wh, 730, "workarea height = 768 - 38");
    }

    /// Floatbar bottombar: bar is at screen bottom with gap, tiling starts at screen top.
    #[test]
    fn workarea_floatbar_bottombar_starts_at_screen_top() {
        let rect = Rect { x: 0, y: 0, w: 1366, h: 768 };
        let bar_h = 38;
        let gaps_oh = 14;
        let (wy, wh, by) = simulate_bar_pos(rect, bar_h, gaps_oh, true, false, true);
        assert_eq!(wy, 0, "tiling starts at screen top for bottombar");
        assert_eq!(wh, 716, "workarea height = 768 - 14 - 38");
        assert_eq!(by, 716, "bar bottom edge is at wh");
    }

    /// Hidden bar: full monitor available.
    #[test]
    fn workarea_hidden_bar_full_monitor() {
        let rect = Rect { x: 0, y: 0, w: 1366, h: 768 };
        let bar_h = 38;
        let gaps_oh = 14;
        let (wy, wh, by) = simulate_bar_pos(rect, bar_h, gaps_oh, true, true, false);
        assert_eq!(wy, 0, "full monitor height with hidden bar");
        assert_eq!(wh, 768);
        assert_eq!(by, -52, "hidden bar position is negative");
    }

    /// Multi-monitor: workarea y per monitor respects individual `wy`.
    #[test]
    fn workarea_per_monitor_y_respects_individual_bar_pos() {
        // Monitor 1: at screen top, standard bar config.
        let r1 = Rect { x: 0, y: 0, w: 1366, h: 768 };
        // Monitor 2: positioned below monitor 1 (e.g. stacked vertically).
        let r2 = Rect { x: 0, y: 768, w: 1366, h: 768 };
        let bar_h = 38;
        let gaps_oh = 14;

        let (wy1, wh1, _) = simulate_bar_pos(r1, bar_h, gaps_oh, true, true, true);
        let (wy2, wh2, _) = simulate_bar_pos(r2, bar_h, gaps_oh, true, true, true);

        // Workarea y for each monitor must equal its tiling start.
        assert_eq!(wy1, 52); // 0 + 14 + 38
        assert_eq!(wy2, 768 + 52); // 768 + 14 + 38

        // Workareas must not overlap.
        let wa1_bottom = wy1 + wh1;
        let wa2_top = wy2;
        assert!(wa1_bottom <= wa2_top, "workarea 1 must not extend past workarea 2");
    }

    /// Tiny screen: bar + gap exceeds screen height, workarea height clamps
    /// to 0 (the `.max(0)` guard in `work_area_for_monitor`).
    #[test]
    fn workarea_tiny_screen_no_underflow() {
        let rect = Rect { x: 0, y: 0, w: 200, h: 50 };
        let bar_h = 38;
        let gaps_oh = 14;
        // Bar (38) + gap (14) = 52 > screen height (50), wh becomes -2,
        // but the .max(0) guard clamps the workarea height to 0.
        let (wy, wh, _) = simulate_bar_pos(rect, bar_h, gaps_oh, true, true, true);
        assert_eq!(wy, 52); // still computed as gaps.oh + bar_h
        assert_eq!(wh, -2, "raw wh underflows on tiny screen");
        // The actual workarea uses wh.max(0) as u32 → 0
        let clamped_h = wh.max(0) as u32;
        assert_eq!(clamped_h, 0, "workarea height should clamp to 0");
    }

    // ========================================================================
    // Fullscreen bar visibility — regression fix
    // ========================================================================
    // The fix adds a `monitor_fullscreen(mi)` guard in `draw_bars()` so
    // that `set_mapped(win, true)` is never called for bar windows on
    // monitors that have a visible fullscreen client.  The monitor_fullscreen
    // method delegates to `policy_is_visible()`, so correctness follows from
    // the policy layer.  These tests cover the decision surface directly.

    /// `is_visible` correctly identifies when a fullscreen client should
    /// hide the bar: visible fullscreen → bar hidden.
    #[test]
    fn policy_is_visible_fullscreen_visible_hides_bars() {
        // Fullscreen client on the same tag: visible.
        assert!(policy_is_visible(false, 0b01, 0b01, false));
        // Sticky fullscreen on any tag: visible.
        assert!(policy_is_visible(true, 0b10, 0b01, false));
    }

    /// A fullscreen client on an inactive workspace is invisible, so bars
    /// stay mapped (only the monitor's active tag is checked).
    #[test]
    fn policy_is_visible_fullscreen_inactive_workspace() {
        // Fullscreen client on workspace 1, monitor on workspace 0.
        assert!(!policy_is_visible(false, 0b10, 0b01, false));
    }

    /// The `hidden` flag always prevents visibility.
    #[test]
    fn policy_is_visible_hidden_wins() {
        assert!(!policy_is_visible(false, 0b01, 0b01, true));
        assert!(!policy_is_visible(true, 0b00, 0b00, true));
    }

    /// `fullscreen_windows_on_monitor` returns the full set of visible
    /// fullscreen clients on a given monitor, matching `monitor_fullscreen`
    /// semantics.
    #[test]
    fn fullscreen_windows_on_monitor_single_monitor() {
        let clients = [
            ClientState { win: 1, mon: 0, pip_wallpaper: false, fullscreen: true },
            ClientState { win: 2, mon: 0, pip_wallpaper: false, fullscreen: true },
            ClientState { win: 3, mon: 0, pip_wallpaper: false, fullscreen: false },
        ];
        let results = fullscreen_windows_on_monitor(&clients, 0, |_, _| true);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].0, 0); // index 0
        assert_eq!(results[1].0, 1); // index 1
    }

    /// `fullscreen_windows_on_monitor` respects visibility filtering.
    #[test]
    fn fullscreen_windows_on_monitor_respects_visibility() {
        let clients = [
            ClientState { win: 100, mon: 0, pip_wallpaper: false, fullscreen: true },
            ClientState { win: 200, mon: 0, pip_wallpaper: false, fullscreen: true },
            ClientState { win: 300, mon: 0, pip_wallpaper: false, fullscreen: true },
        ];
        // Only index 0 is "visible".
        let results = fullscreen_windows_on_monitor(&clients, 0, |idx, _| idx == 0);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, 0);
    }

    /// `fullscreen_windows_on_monitor` is per-monitor: fullscreen on
    /// a different monitor is excluded.
    #[test]
    fn fullscreen_windows_on_monitor_multi_monitor_independent() {
        let clients = [
            ClientState { win: 400, mon: 0, pip_wallpaper: false, fullscreen: true },
            ClientState { win: 500, mon: 1, pip_wallpaper: false, fullscreen: true },
            ClientState { win: 600, mon: 0, pip_wallpaper: false, fullscreen: false },
        ];
        let mono_results = fullscreen_windows_on_monitor(&clients, 0, |_, _| true);
        let mon1_results = fullscreen_windows_on_monitor(&clients, 1, |_, _| true);
        assert_eq!(mono_results.len(), 1);
        assert_eq!(mon1_results.len(), 1);
        assert_eq!(mono_results[0].1, 400); // win on monitor 0
        assert_eq!(mon1_results[0].1, 500); // win on monitor 1
    }

    /// `map_allowed` semantics: fullscreen clients always allowed,
    /// non-fullscreen clients blocked when a fullscreen owner exists.
    #[test]
    fn policy_map_allowed_fullscreen_stack_semantics() {
        let owner = Some(1000u64);

        // Fullscreen client: always allowed (stack).
        assert!(policy_map_allowed(true, owner, 2000));
        assert!(policy_map_allowed(true, owner, 1000));

        // Non-fullscreen: blocked unless no owner.
        assert!(!policy_map_allowed(false, owner, 2000));

        // No owner: everything allowed.
        assert!(policy_map_allowed(false, None, 2000));
        assert!(policy_map_allowed(true, None, 2000));
    }
}
