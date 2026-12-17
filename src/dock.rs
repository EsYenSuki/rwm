//! Auto-hiding application dock.
//!
//! The dock is a per-monitor override-redirect overlay, like the bar: one
//! InputOnly trigger strip in the bottom screen gap and two ARGB windows
//! above it — a translucent **background** window and a transparent **icon**
//! window stacked on top. The background has no rounded corners and no
//! border; it is a flat translucent rectangle whose width follows the icon
//! row and whose height is fixed. The icon window draws only the application
//! icons. Both windows appear and disappear without animation (mapped and
//! unmapped at their final position). This module owns the pure layout and
//! magnification math plus the desktop-file/icon helpers. `wm.rs` feeds it
//! the live client list and turns its items into click actions.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use x11rb::protocol::xproto::Window;

use crate::config;

/// Stable pixel source shared by the model and the XRender picture cache.
#[derive(Clone)]
pub struct DockIcon {
    /// Monotonic source id. Pinned launchers use the high half of the id space
    /// so they can never collide with ids handed out for window icons.
    pub id: u64,
    pub width: u32,
    pub height: u32,
    /// Premultiplied `0xAARRGGBB` pixels, row-major.
    pub pixels: Arc<Vec<u32>>,
}

impl DockIcon {
    pub fn new(id: u64, width: u32, height: u32, pixels: Vec<u32>) -> Self {
        Self {
            id,
            width,
            height,
            pixels: Arc::new(pixels),
        }
    }
}

/// What one dock slot launches, restores or hides.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ItemKind {
    /// A pinned launcher (index into `config::DOCK_APPS`).
    Pinned(usize),
    /// One running window.
    Window(Window),
}

impl ItemKind {
    /// Whether a slot that just appeared should rise in from the bottom.
    /// Pinned launchers are part of the dock's resting row and simply occupy
    /// their slot; only newly spawned window icons animate in.
    pub fn enters(self) -> bool {
        matches!(self, ItemKind::Window(_))
    }
}

#[derive(Clone)]
pub struct DockItem {
    pub kind: ItemKind,
    /// For a window slot, the pinned app it belongs to (if any). A window that
    /// replaces a pinned launcher keeps the icon in place, so it does not rise
    /// in; a window replacing a spent launcher does not drop out.
    pub pinned_index: Option<usize>,
    pub icon: Option<Arc<DockIcon>>,
    /// Iconified (unmapped) windows stay in the dock so a click can restore
    /// them; their indicator dot is drawn dim instead of the workspace color.
    pub hidden: bool,
    /// Whether this item is a running window on the current workspace. Drives
    /// the running indicator: a mapped window gets a tag-colored dot, a hidden
    /// (unmapped) one a grey dot, and a pinned launcher for an app that is not
    /// open on this workspace no dot at all.
    pub running: bool,
    pub focused: bool,
    pub urgent: bool,
    /// Current (magnified) icon side in pixels.
    pub size: f32,
    /// Left edge of the icon cell inside the dock window.
    pub x: f32,
}

/// Content identity used to avoid rebuilding pixels on every 60 Hz tick.
pub type ItemSig = (ItemKind, bool, bool, bool, bool, u64);

fn item_signature(item: &DockItem) -> ItemSig {
    (
        item.kind,
        item.hidden,
        item.running,
        item.focused,
        item.urgent,
        item.icon.as_ref().map_or(0, |icon| icon.id),
    )
}

/// Whether a newly appeared window icon takes over the pinned launcher that
/// was already in the old row. That slot never left the screen, so it should
/// not rise in; an additional window of the same app appears beside the
/// existing window icons and does animate.
pub fn replaces_launcher(item: &DockItem, old: &[DockItem]) -> bool {
    item.pinned_index
        .is_some_and(|idx| old.iter().any(|it| it.kind == ItemKind::Pinned(idx)))
}

/// Whether a window icon that left the row is replaced by its app's pinned
/// launcher. Closing the last window of a pinned app keeps the icon in place;
/// when another window remains, the closed window's icon drops out instead.
pub fn replaced_by_launcher(item: &DockItem, new_kinds: &[ItemKind]) -> bool {
    item.pinned_index
        .is_some_and(|idx| new_kinds.contains(&ItemKind::Pinned(idx)))
}

/// An in-flight launch animation for a pinned app. While the app has no window
/// on the current workspace, its icon bounces up and down until it appears.
#[derive(Clone, Copy)]
pub struct LaunchAnim {
    /// Index into `config::DOCK_APPS`.
    pub idx: usize,
    pub started: Instant,
}

impl LaunchAnim {
    /// Vertical offset in pixels for the icon at `now`; negative is upward.
    /// Up uses `cubic-bezier(0,.5,.5,1)`, down uses `cubic-bezier(.5,0,1,.5)`.
    pub fn offset(&self, now: Instant) -> f32 {
        let amp = config::DOCK_LAUNCH_BOUNCE as f32;
        let up = (config::DOCK_LAUNCH_UP_MS as f32 / 1000.0).max(0.001);
        let down = (config::DOCK_LAUNCH_DOWN_MS as f32 / 1000.0).max(0.001);
        let cycle = up + down;
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        let phase = elapsed % cycle;
        if phase < up {
            let e = cubic_bezier(0.0, 0.5, 0.5, 1.0, phase / up);
            -amp * e
        } else {
            let e = cubic_bezier(0.5, 0.0, 1.0, 0.5, (phase - up) / down);
            -amp * (1.0 - e)
        }
    }
}

/// Animated press-down state for one dock icon. The icon eases down to
/// `DOCK_PRESS_SCALE` while the button is held, then springs back to 1.0 on
/// release. Opacity is derived from the current scale, so both move together.
#[derive(Clone, Copy)]
pub struct PressAnim {
    pub kind: ItemKind,
    pub started: Instant,
    /// `true` while held (easing toward the pressed scale); `false` while
    /// releasing (easing back to normal).
    pub down: bool,
    /// Scale at the start of this phase, so a release mid-press is smooth.
    pub from: f32,
}

/// Rise-in animation for a newly appeared dock icon.
#[derive(Clone, Copy)]
pub struct EnterAnim {
    pub kind: ItemKind,
    pub started: Instant,
}

impl EnterAnim {
    fn delay() -> Duration {
        Duration::from_millis(config::DOCK_ENTER_DELAY_MS)
    }
    fn duration() -> Duration {
        Duration::from_millis(config::DOCK_ENTER_MS)
    }
    /// 0.0 at start (fully below) -> 1.0 when settled.
    pub fn progress(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.started);
        let delay = Self::delay();
        if elapsed <= delay {
            return 0.0;
        }
        let t = (elapsed - delay).as_secs_f32() / Self::duration().as_secs_f32().max(0.001);
        cubic_bezier(0.2, 0.9, 0.2, 1.0, t.clamp(0.0, 1.0))
    }
    pub fn finished(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= Self::delay() + Self::duration()
    }
    /// Vertical offset in pixels (positive = below resting position).
    pub fn offset(&self, now: Instant, max_h: i32) -> f32 {
        let p = self.progress(now);
        (1.0 - p) * (max_h as f32 + config::DOCK_PADDING as f32)
    }
}

/// Drop-out animation for a dock slot that left the row because its window was
/// closed (or moved to another workspace). The icon keeps its horizontal spot
/// while the pill shrinks and the neighbours slide, then falls and fades until
/// it is gone.
#[derive(Clone)]
pub struct ExitAnim {
    /// Frozen copy of the removed slot, including its icon and last size.
    pub item: DockItem,
    /// Icon centre relative to the pill centre at the moment it left, so the
    /// icon stays anchored on screen while the window resizes around it.
    pub center_offset: f32,
    pub started: Instant,
}

impl ExitAnim {
    fn duration() -> Duration {
        Duration::from_millis(config::DOCK_EXIT_MS)
    }
    /// 0.0 at the old resting position -> 1.0 when fully gone. Accelerates
    /// downward like something falling out of the dock.
    pub fn progress(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.started).as_secs_f32()
            / Self::duration().as_secs_f32().max(0.001);
        cubic_bezier(0.45, 0.05, 1.0, 0.7, t.clamp(0.0, 1.0))
    }
    pub fn finished(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= Self::duration()
    }
    /// Vertical offset in pixels (positive = downward).
    pub fn offset(&self, now: Instant) -> f32 {
        self.progress(now) * config::DOCK_EXIT_DROP as f32
    }
    /// Opacity multiplier, fading to fully transparent as the icon drops.
    pub fn alpha(&self, now: Instant) -> f32 {
        1.0 - self.progress(now)
    }
}

/// Smooth transition of the pill width and the neighbours' positions when the
/// row gains or loses a slot. The pill grows/shrinks and the existing icons
/// slide left and right to open a gap, while a newly added icon rises in.
#[derive(Clone)]
pub struct SlideAnim {
    pub started: Instant,
    /// Pill width when the row changed.
    pub from_width: i32,
    /// Old icon centres relative to the pill centre, per kind.
    pub from_centers: Vec<(ItemKind, f32)>,
}

impl SlideAnim {
    fn duration() -> Duration {
        Duration::from_millis(config::DOCK_SLIDE_MS)
    }
    /// 0.0 at the old layout, 1.0 at the new one. Eases out so the space opens
    /// quickly and settles gently.
    pub fn progress(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.started).as_secs_f32()
            / Self::duration().as_secs_f32().max(0.001);
        cubic_bezier(0.2, 0.9, 0.2, 1.0, t.clamp(0.0, 1.0))
    }
    pub fn finished(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= Self::duration()
    }
}

impl PressAnim {
    /// Start the press-down phase from the given scale.
    pub fn down(kind: ItemKind, now: Instant, from: f32) -> Self {
        Self {
            kind,
            started: now,
            down: true,
            from,
        }
    }

    /// Switch to the release phase, starting from the scale currently shown so
    /// a release mid-press does not jump.
    pub fn release(&self, now: Instant) -> Self {
        Self {
            kind: self.kind,
            started: now,
            down: false,
            from: self.scale(now),
        }
    }

    fn duration_ms(&self) -> u64 {
        if self.down {
            config::DOCK_PRESS_DOWN_MS
        } else {
            config::DOCK_PRESS_UP_MS
        }
    }

    fn eased(&self, now: Instant) -> f32 {
        let dur = (self.duration_ms() as f32 / 1000.0).max(0.001);
        let t = (now.saturating_duration_since(self.started).as_secs_f32() / dur).clamp(0.0, 1.0);
        if self.down {
            // Quick, responsive ease-out.
            cubic_bezier(0.2, 0.8, 0.2, 1.0, t)
        } else {
            // Slight overshoot on the way back for a springy feel.
            cubic_bezier(0.34, 1.4, 0.64, 1.0, t)
        }
    }

    /// Current scale at `now`.
    pub fn scale(&self, now: Instant) -> f32 {
        let target = if self.down {
            config::DOCK_PRESS_SCALE
        } else {
            1.0
        };
        let e = self.eased(now);
        self.from + (target - self.from) * e
    }

    /// Whether this phase has run to completion.
    pub fn finished(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started).as_millis() as u64 >= self.duration_ms()
    }
}

/// Evaluate the `y` of a CSS-style cubic-bezier timing function at time `x`.
/// The curve runs from (0,0) to (1,1) with control points (x1,y1),(x2,y2).
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let bezier = |t: f32, a: f32, b: f32| {
        let mt = 1.0 - t;
        3.0 * mt * mt * t * a + 3.0 * mt * t * t * b + t * t * t
    };
    // Bisection is plenty accurate here and cannot diverge like Newton can.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    let mut t = x;
    for _ in 0..24 {
        let bx = bezier(t, x1, x2);
        if (bx - x).abs() < 1e-4 {
            break;
        }
        if bx < x {
            lo = t;
        } else {
            hi = t;
        }
        t = (lo + hi) / 2.0;
    }
    bezier(t, y1, y2)
}

/// Eased 0..1 strength ramp for the cursor-driven icon magnification. Entering
/// the dock ramps it up and leaving ramps it down, so icons grow/shrink
/// smoothly instead of snapping to the magnified size on the first frame.
#[derive(Clone, Copy)]
pub struct MagnifyAnim {
    started: Instant,
    from: f32,
    to: f32,
}

impl MagnifyAnim {
    const DURATION: Duration = Duration::from_millis(config::DOCK_MAGNIFY_MS);

    fn value(&self, now: Instant) -> f32 {
        let dur = Self::DURATION.as_secs_f32().max(0.001);
        let t = (now.saturating_duration_since(self.started).as_secs_f32() / dur).clamp(0.0, 1.0);
        let eased = cubic_bezier(0.2, 0.8, 0.2, 1.0, t);
        self.from + (self.to - self.from) * eased
    }

    fn finished(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= Self::DURATION
    }
}

#[derive(PartialEq, Eq, Clone)]
pub struct PaneSig {
    items: Vec<ItemSig>,
    cursor: Option<i32>,
}

/// One monitor's dock state and windows.
pub struct DockPane {
    pub trigger: Window,
    /// Translucent background window — flat fill, no rounded corners, no
    /// border, no icons. Input-transparent (empty input shape).
    pub bg: Window,
    /// Icon window — transparent background, draws only the application
    /// icons. Receives all pointer events for the dock.
    pub icons: Window,
    pub mapped: bool,
    pub trigger_mapped: bool,
    pub hovered: bool,
    pub trigger_hovered: bool,
    /// Earliest instant the dock may hide after the pointer left it.
    pub hide_at: Option<Instant>,
    /// Animated press (shrink + fade) for the held icon, if any.
    pub press: Option<PressAnim>,
    /// In-flight launch bounce for a pinned app with no window on this
    /// workspace yet.
    pub loading: Option<LaunchAnim>,
    /// Whether the dock should be on screen. There is no slide animation: the
    /// windows are mapped and unmapped at their final position.
    pub shown: bool,
    pub items: Vec<DockItem>,
    signature: PaneSig,
    pub dirty: bool,
    /// Cursor x in root coordinates, including while the pointer is on the
    /// trigger strip, so the icons begin growing before it enters the pill.
    pub cursor_x: Option<f32>,
    /// Eased 0..1 multiplier on the cursor-driven growth. 0 keeps the icons at
    /// their resting size, 1 is full magnification. Ramped on enter/leave.
    pub magnify: f32,
    /// In-flight magnification ramp, if any.
    pub magnify_anim: Option<MagnifyAnim>,
    /// Polling the pointer while the dock is shown and the pointer is near it
    /// but not over any dock window. Keeps the dock open and the icons
    /// magnifying without an input window in the larger trigger zone, so
    /// clicks there reach the client underneath.
    pub grace: bool,
    /// The current workspace has no windows, so the dock is pinned visible.
    /// In that case nothing sits under the dock and its icon window may take
    /// input across the full rectangle (headroom included) for hover-driven
    /// magnification.
    pub always_shown: bool,
    /// When the current workspace became empty while the dock was hidden. The
    /// dock waits `DOCK_EMPTY_SHOW_DELAY_MS` from this instant before pinning
    /// itself open, so a workspace switch does not pop the dock up at once.
    pub empty_since: Option<Instant>,
    /// Newly appeared item kinds animate in from the bottom.
    pub enter: Vec<EnterAnim>,
    /// Icons whose slot just left the row; they drop down and fade out.
    pub exit: Vec<ExitAnim>,
    /// Pill width / neighbour slide for a row that gained or lost a slot.
    pub slide: Option<SlideAnim>,
    /// Known kinds from the previous built row (used to detect new icons).
    pub known_kinds: Vec<ItemKind>,
    /// Workspace mask the previous row was built for. A workspace switch
    /// replaces the whole row at once, and those icons must not rise in.
    pub known_tags: u32,
    pub win_x: i32,
    pub win_y: i32,
    pub win_w: i32,
    pub win_h: i32,
    /// Height of the translucent background. Shorter than `win_h` so magnified
    /// icons can grow upward past the top edge of the background.
    pub bg_h: i32,
    /// Last geometry applied to each X window, so an idle pane sends none.
    pub placed: (i32, i32, i32, i32),
    pub trigger_placed: (i32, i32, i32, i32),
    /// Background rectangle inside the dock window: `(x, y, w, h)`. Shorter
    /// than the window and bottom-aligned, so icons growing upward extend
    /// above the background.
    pub panel: (i32, i32, i32, i32),
    /// Last input shape applied to the icon window.
    pub shape: (i32, i32, i32, i32),
    /// Whether the dock windows are currently stacked in the overlay layer.
    pub raised: bool,
}

impl Default for DockPane {
    fn default() -> Self {
        Self {
            trigger: 0,
            bg: 0,
            icons: 0,
            mapped: false,
            trigger_mapped: false,
            hovered: false,
            trigger_hovered: false,
            hide_at: None,
            press: None,
            loading: None,
            shown: false,
            items: Vec::new(),
            signature: PaneSig {
                items: Vec::new(),
                cursor: None,
            },
            dirty: false,
            cursor_x: None,
            magnify: 0.0,
            magnify_anim: None,
            grace: false,
            always_shown: false,
            empty_since: None,
            enter: Vec::new(),
            exit: Vec::new(),
            slide: None,
            known_kinds: Vec::new(),
            known_tags: 0,
            win_x: 0,
            win_y: 0,
            win_w: 1,
            win_h: 1,
            bg_h: 1,
            placed: (0, 0, 1, 1),
            trigger_placed: (-1, -1, 1, 1),
            panel: (0, 0, 1, 1),
            shape: (-1, -1, 1, 1),
            raised: false,
        }
    }
}

impl DockPane {
    /// Forget the X windows when the monitor UI is destroyed.
    pub fn clear_windows(&mut self) {
        self.trigger = 0;
        self.bg = 0;
        self.icons = 0;
        self.mapped = false;
        self.trigger_mapped = false;
        self.hovered = false;
        self.trigger_hovered = false;
        self.hide_at = None;
        self.press = None;
        self.loading = None;
        self.shown = false;
        self.magnify = 0.0;
        self.magnify_anim = None;
        self.grace = false;
        self.always_shown = false;
        self.empty_since = None;
        self.enter.clear();
        self.exit.clear();
        self.slide = None;
        self.known_kinds.clear();
        self.known_tags = 0;
        self.items.clear();
        self.signature = PaneSig {
            items: Vec::new(),
            cursor: None,
        };
        self.placed = (0, 0, 1, 1);
        self.trigger_placed = (-1, -1, 1, 1);
        self.raised = false;
    }

    /// Earliest instant this pane wants another refresh, if it is waiting on a
    /// hide deadline, the empty-workspace show delay, or an
    /// enter/exit/slide/press/magnify animation frame.
    pub fn next_deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        let animating = self.loading.is_some()
            || self.press.as_ref().is_some_and(|p| !p.finished(now))
            || self.magnify_anim.is_some_and(|a| !a.finished(now))
            || self.slide.as_ref().is_some_and(|s| !s.finished(now))
            || self.enter.iter().any(|e| !e.finished(now))
            || self.exit.iter().any(|e| !e.finished(now));
        let mut next = self.hide_at;
        let mut consider = |at: Instant| {
            next = Some(next.map_or(at, |n| n.min(at)));
        };
        if animating {
            consider(now + Duration::from_millis(16));
        }
        // While the pointer is in the larger trigger zone (outside every dock
        // window) keep sampling its position. This is what lets the dock stay
        // open and the icons keep magnifying there without an input window
        // swallowing clicks.
        if self.grace && self.shown {
            consider(now + Duration::from_millis(config::DOCK_GRACE_POLL_MS));
        }
        // A freshly empty workspace pins the dock open only after a short wait.
        if !self.shown
            && let Some(since) = self.empty_since
        {
            let show_at = since + Duration::from_millis(config::DOCK_EMPTY_SHOW_DELAY_MS);
            if show_at > now {
                consider(show_at);
            }
        }
        next
    }

    /// Show or hide the dock. The window is mapped and unmapped at its final
    /// position; there is no slide animation.
    #[allow(dead_code)]
    pub fn set_shown(&mut self, shown: bool) {
        self.shown = shown;
    }

    /// Recompute item sizes and the background geometry from the current
    /// cursor.
    ///
    /// The row is anchored to the monitor centre in root coordinates, not to
    /// the window, so shrinking or growing the window as the icons magnify
    /// never feeds back into the magnification. The window is exactly as wide
    /// as the icon row plus padding. The window height is fixed at
    /// `win_h` (tall enough for the largest icon); the background is shorter
    /// (`bg_h`) and bottom-aligned, so magnified icons grow upward past it.
    pub fn layout(&mut self, monitor_center: i32, monitor_w: i32) -> bool {
        let n = self.items.len();
        if n == 0 {
            self.items.clear();
            self.win_w = 1;
            self.panel = (0, 0, 1, 1);
            self.slide = None;
            return false;
        }
        let base = config::DOCK_ICON_SIZE as f32;
        let max = config::DOCK_ICON_MAX.max(config::DOCK_ICON_SIZE) as f32;
        let gap = config::DOCK_ICON_GAP as f32;
        let pad = config::DOCK_PADDING as f32;
        let radius = config::DOCK_MAGNIFY_RADIUS.max(1.0);
        let strength = self.magnify.clamp(0.0, 1.0);

        let base_row_w = n as f32 * base + (n.saturating_sub(1)) as f32 * gap;
        let first_center = monitor_center as f32 - base_row_w / 2.0 + base / 2.0;
        let mut sizes = Vec::with_capacity(n);
        for (i, item) in self.items.iter_mut().enumerate() {
            let center = first_center + i as f32 * (base + gap);
            let target = match self.cursor_x {
                Some(cursor) => {
                    base + (max - base) * magnify((cursor - center).abs(), radius) * strength
                }
                None => base,
            };
            item.size = target;
            sizes.push(target);
        }

        let row_w: f32 = sizes.iter().sum::<f32>() + (n.saturating_sub(1)) as f32 * gap;
        let want_w = (row_w + 2.0 * pad).round().max(1.0) as i32;
        let target_w = want_w.clamp(1, monitor_w.max(1));
        self.win_w = target_w;
        let row_left = ((target_w as f32 - row_w) / 2.0).round();
        let mut x = row_left;
        for (item, size) in self.items.iter_mut().zip(sizes.iter().copied()) {
            item.x = x;
            x += size + gap;
        }

        // Animate the pill width and slide the existing neighbours to their new
        // slots. Each icon eases from its old centre to the new one, so the gap
        // for a newly added icon opens smoothly instead of jumping.
        if let Some(slide) = self.slide.take() {
            let now = Instant::now();
            let p = slide.progress(now);
            if !slide.finished(now) {
                let anim_w = (slide.from_width as f32
                    + (target_w as f32 - slide.from_width as f32) * p)
                    .round()
                    .max(1.0) as i32;
                self.win_w = anim_w.clamp(1, monitor_w.max(1));
                let target_half = target_w as f32 / 2.0;
                let anim_half = self.win_w as f32 / 2.0;
                for item in &mut self.items {
                    let target_off = item.x + item.size / 2.0 - target_half;
                    let off = slide
                        .from_centers
                        .iter()
                        .find(|(kind, _)| *kind == item.kind)
                        .map(|(_, from)| from + (target_off - *from) * p)
                        .unwrap_or(target_off);
                    item.x = (anim_half + off - item.size / 2.0).round();
                }
                self.slide = Some(slide);
            }
        }

        // The background is shorter than the window and bottom-aligned, with
        // equal padding (DOCK_PADDING) on all sides of the resting icons.
        // Magnified icons grow upward past the top edge of the background.
        let bg_h = self.bg_h.max(1).min(self.win_h);
        let bg_y = (self.win_h - bg_h).max(0);
        self.panel = (0, bg_y, self.win_w.max(1), bg_h);
        true
    }

    /// Width of the pill with every icon at its resting size. The trigger strip
    /// uses this so hovering the dock's own footprint reveals it, before any
    /// magnification widens the row.
    pub fn resting_width(&self) -> i32 {
        let n = self.items.len();
        if n == 0 {
            return 0;
        }
        let base = config::DOCK_ICON_SIZE;
        let gap = config::DOCK_ICON_GAP;
        n as i32 * base + (n as i32 - 1) * gap + 2 * config::DOCK_PADDING
    }

    /// Item under a point in dock-window coordinates. Icons sit at the bottom
    /// of the background with `DOCK_PADDING` below them, and grow upward, so
    /// the hit area extends above the background for magnified icons.
    pub fn item_at(&self, x: f32, y: f32) -> Option<ItemKind> {
        let (_, bg_y, _, bg_h) = self.panel;
        let pad = config::DOCK_PADDING as f32;
        let icon_bottom = bg_y as f32 + bg_h as f32 - pad;
        for item in &self.items {
            let top = icon_bottom - item.size;
            if x >= item.x && x < item.x + item.size && y >= top && y < icon_bottom {
                return Some(item.kind);
            }
        }
        None
    }

    /// Update the content signature and report whether the dock needs a repaint.
    pub fn set_items(&mut self, items: Vec<DockItem>) -> bool {
        let sig = PaneSig {
            items: items.iter().map(item_signature).collect(),
            cursor: self.cursor_x.map(|x| x.round() as i32),
        };
        let changed = sig != self.signature;
        // Only a change in the row's actual slots starts the width/position
        // slide; a window's dot/focus state or a cursor move does not.
        let row_changed = self.items.len() != items.len()
            || self
                .items
                .iter()
                .map(|i| i.kind)
                .ne(items.iter().map(|i| i.kind));
        if row_changed && !self.items.is_empty() {
            let center = self.win_w as f32 / 2.0;
            let from_centers = self
                .items
                .iter()
                .map(|i| (i.kind, i.x + i.size / 2.0 - center))
                .collect();
            self.slide = Some(SlideAnim {
                started: Instant::now(),
                from_width: self.win_w,
                from_centers,
            });
        }
        self.signature = sig;
        self.items = items;
        changed
    }

    /// True when a root-space point is inside the larger trigger zone around
    /// the dock: `DOCK_TRIGGER_EXTRA_W` to each side and from the top of the
    /// icon window down to the bottom of the monitor. That zone deliberately
    /// has no input window; the pointer is sampled here instead so clicks go
    /// to whatever client is underneath.
    pub fn keep_open_at(&self, rect_x: i32, rect_w: i32, bottom: i32, x: i32, y: i32) -> bool {
        let x0 = (self.win_x - config::DOCK_TRIGGER_EXTRA_W).max(rect_x);
        let x1 = (self.win_x + self.win_w + config::DOCK_TRIGGER_EXTRA_W)
            .min(rect_x + rect_w.max(0));
        x >= x0 && x < x1 && y >= self.win_y && y < bottom
    }

    /// Mark the pane dirty when only the cursor moved.
    pub fn set_cursor(&mut self, x: Option<f32>) -> bool {
        let sig = self.cursor_x.map(|x| x.round() as i32);
        let new = x.map(|x| x.round() as i32);
        self.cursor_x = x;
        if new != sig {
            self.signature.cursor = new;
            true
        } else {
            false
        }
    }

    /// Target the magnification strength for whether the pointer is inside the
    /// dock. Only starts a new ramp when the target actually changes, so the
    /// animation is not restarted on every frame.
    pub fn set_pointer_inside(&mut self, inside: bool, now: Instant) {
        let to = if inside { 1.0 } else { 0.0 };
        let current = self.magnify_anim.map(|a| a.to).unwrap_or(self.magnify);
        if (current - to).abs() < 1e-4 {
            return;
        }
        self.magnify_anim = Some(MagnifyAnim {
            started: now,
            from: self.magnify,
            to,
        });
    }

    /// Advance the magnification ramp. Returns whether it is still animating.
    pub fn step_magnify(&mut self, now: Instant) -> bool {
        let Some(anim) = self.magnify_anim else {
            return false;
        };
        if anim.finished(now) {
            self.magnify = anim.to;
            self.magnify_anim = None;
            false
        } else {
            self.magnify = anim.value(now);
            true
        }
    }
}

/// Smooth 0..1 falloff used for the grow field. Squaring the smoothstep gives a
/// broad plateau under the pointer and a quick taper at the radius edge.
pub fn magnify(distance: f32, radius: f32) -> f32 {
    if radius <= 0.0 {
        return 0.0;
    }
    let t = (1.0 - distance / radius).clamp(0.0, 1.0);
    let s = t * t * (3.0 - 2.0 * t);
    s * (0.35 + 0.65 * s)
}

/// Pack an unpremultiplied RGBA color into a premultiplied ARGB word. Used
/// by `indicator_pixels`.
pub fn argb_u32(color: [u8; 4]) -> u32 {
    let a = u32::from(color[3]);
    let premul = |c: u8| (u32::from(c) * a + 127) / 255;
    a << 24 | premul(color[0]) << 16 | premul(color[1]) << 8 | premul(color[2])
}

/// Flat translucent fill for the background window. No rounded corners, no
/// border — every pixel is the same premultiplied `DOCK_PANEL_COLOR`.
pub fn panel_pixels(w: u32, h: u32) -> Vec<u32> {
    let px = argb_u32(config::DOCK_PANEL_COLOR);
    vec![px; (w * h) as usize]
}

/// Anti-aliased filled circle used as the running-indicator dot. `color` is
/// unpremultiplied RGBA; the result is premultiplied ARGB for `composite_argb`.
pub fn indicator_pixels(d: u32, color: [u8; 4]) -> Vec<u32> {
    let d = d.max(1);
    let center = (d as f32 - 1.0) / 2.0;
    let radius = d as f32 / 2.0;
    let mut px = Vec::with_capacity((d * d) as usize);
    for y in 0..d {
        for x in 0..d {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let coverage = (radius - dist + 0.5).clamp(0.0, 1.0);
            let a = (f32::from(color[3]) * coverage).round() as u8;
            px.push(argb_u32([color[0], color[1], color[2], a]));
        }
    }
    px
}

/// A neutral window glyph for clients that publish no `_NET_WM_ICON`. Keeping
/// the fallback in the dock (not a font glyph) makes every slot the same size.
pub fn placeholder_icon(id: u64) -> DockIcon {
    const S: u32 = 64;
    let mut pixels = crate::simd::rounded_rect_pixels(S, S, 15, 205, 205, 218, 255);
    let inner = crate::simd::rounded_rect_pixels(40, 30, 8, 58, 57, 82, 255);
    for y in 0..30 {
        for x in 0..40 {
            pixels[((y + 18) * S + (x + 12)) as usize] = inner[(y * 40 + x) as usize];
        }
    }
    DockIcon::new(id, S, S, pixels)
}

/// Parsed fields of a pinned `.desktop` file.
#[derive(Clone)]
pub struct PinnedDesktop {
    pub path: PathBuf,
    pub icon_name: String,
    pub exec: String,
    /// `exec` split into argv once, so launching does not pay for a shell.
    pub argv: Vec<String>,
    /// `Terminal=true` entries must be run through gio (or a terminal).
    pub terminal: bool,
    /// `DBusActivatable=true` entries rely on D-Bus activation, not `exec`.
    pub dbus_activatable: bool,
}

impl PinnedDesktop {
    /// Index of the program in `argv`, or `None` when gio must be used.
    /// Leading `NAME=VALUE` tokens are environment assignments, not argv, so a
    /// command like `MOZ_X11_EGL=1 zen-browser` still runs directly.
    fn direct_program_index(&self) -> Option<usize> {
        if self.terminal || self.dbus_activatable {
            return None;
        }
        self.argv.iter().position(|arg| !is_env_assignment(arg))
    }
}

/// Whether one `Exec` token is a leading `NAME=VALUE` environment assignment.
fn is_env_assignment(arg: &str) -> bool {
    let Some((name, _)) = arg.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Split a desktop `Exec` value into arguments without invoking a shell. The
/// desktop-entry spec allows double quotes and backslash escapes; single quotes
/// are accepted too because hand-written entries use them.
fn split_exec(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    cur.push(c);
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                    started = true;
                } else if c == '\\' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                        started = true;
                    }
                } else if c.is_whitespace() {
                    if started {
                        args.push(std::mem::take(&mut cur));
                        started = false;
                    }
                } else {
                    cur.push(c);
                    started = true;
                }
            }
        }
    }
    if started {
        args.push(cur);
    }
    args
}

fn expand_home(path: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~")
        && let Some(home) = env::var_os("HOME")
    {
        return Path::new(&home).join(rest);
    }
    path.to_path_buf()
}

/// Remove `%f`, `%U` and the other field codes from a desktop `Exec` line.
fn strip_field_codes(exec: &str) -> String {
    let bytes = exec.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() && b"fFuUdiCk".contains(&bytes[i + 1]) {
            i += 2;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out.trim().to_string()
}

/// Find and parse one pinned app's desktop entry.
pub fn resolve_pinned(app: &config::DockApp) -> Option<PinnedDesktop> {
    for dir in config::FINDER_APP_DIRS {
        let path = expand_home(Path::new(dir)).join(app.desktop);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let mut icon = String::new();
        let mut exec = String::new();
        let mut terminal = false;
        let mut dbus_activatable = false;
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("Icon=")
                && icon.is_empty()
            {
                icon = value.trim().to_string();
            } else if let Some(value) = line.strip_prefix("Exec=")
                && exec.is_empty()
            {
                exec = strip_field_codes(value);
            } else if let Some(value) = line.strip_prefix("Terminal=") {
                terminal = value.trim().eq_ignore_ascii_case("true");
            } else if let Some(value) = line.strip_prefix("DBusActivatable=") {
                dbus_activatable = value.trim().eq_ignore_ascii_case("true");
            }
        }
        if let Some(command) = app.command {
            // An explicit command replaces the file's Exec; the file is still
            // used for the icon. It is run directly, so its own Terminal and
            // D-Bus activation modes no longer apply.
            exec = command.to_string();
            terminal = false;
            dbus_activatable = false;
        }
        if icon.is_empty() {
            icon = Path::new(app.desktop)
                .file_stem()
                .and_then(OsStr::to_str)
                .unwrap_or_default()
                .to_string();
        }
        let argv = split_exec(&exec);
        return Some(PinnedDesktop {
            path,
            icon_name: icon,
            exec,
            argv,
            terminal,
            dbus_activatable,
        });
    }
    None
}

/// Load a pinned launcher's icon from the desktop `Icon=` name.
pub fn load_pinned_icon(desc: &PinnedDesktop, id: u64) -> Option<DockIcon> {
    let path = crate::finder::Finder::app_icon_path(&desc.icon_name)?;
    let (rgba, width, height) =
        crate::finder::Finder::app_icon_rgba(&path, config::DOCK_ICON_LOAD_SIZE)?;
    let mut argb = vec![0u32; (width * height) as usize];
    crate::simd::premultiply_rgba_to_argb_trunc(&rgba, &mut argb);
    Some(DockIcon::new(id, width, height, argb))
}

/// Launch a pinned app. The parsed `Exec` line is already cached on the pinned
/// runtime, so run its argv directly when possible; `gio launch` is only a
/// fallback for terminal/D-Bus entries and missing `Exec` lines. This avoids
/// both the gio helper and the `sh -c` wrapper, so the app process is forked
/// almost immediately after the click.
pub fn launch_pinned(desc: &PinnedDesktop) -> std::result::Result<(), Box<dyn std::error::Error>> {
    if let Some(program) = desc.direct_program_index() {
        let mut cmd = std::process::Command::new(&desc.argv[program]);
        cmd.args(&desc.argv[program + 1..]);
        // Leading NAME=VALUE tokens are the environment, as the Super+B bind
        // writes `MOZ_X11_EGL=1 ... zen-browser`.
        for assignment in &desc.argv[..program] {
            if let Some((name, value)) = assignment.split_once('=') {
                cmd.env(name, value);
            }
        }
        return crate::wm::spawn_command(cmd);
    }
    if desc.path.is_file() {
        let mut cmd = std::process::Command::new("gio");
        cmd.arg("launch").arg(&desc.path);
        return crate::wm::spawn_command(cmd);
    }
    if !desc.exec.is_empty() {
        return crate::wm::spawn(&desc.exec);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_desktop(exec: &str) -> PinnedDesktop {
        PinnedDesktop {
            path: PathBuf::from("/nonexistent.desktop"),
            icon_name: "sample".to_string(),
            exec: exec.to_string(),
            argv: split_exec(exec),
            terminal: false,
            dbus_activatable: false,
        }
    }

    #[test]
    fn cached_exec_is_spawned_directly_unless_the_entry_needs_gio() {
        assert_eq!(sample_desktop("kitty").direct_program_index(), Some(0));
        assert_eq!(sample_desktop("kitty -1").direct_program_index(), Some(0));
        assert_eq!(
            sample_desktop("MOZ_X11_EGL=1 MOZ_USE_XINPUT2=1 zen-browser")
                .direct_program_index(),
            Some(2)
        );

        let terminal = PinnedDesktop {
            terminal: true,
            ..sample_desktop("kitty")
        };
        assert_eq!(terminal.direct_program_index(), None);

        let dbus = PinnedDesktop {
            dbus_activatable: true,
            ..sample_desktop("kitty")
        };
        assert_eq!(dbus.direct_program_index(), None);

        assert_eq!(sample_desktop("").direct_program_index(), None);
        assert_eq!(sample_desktop("FOO=1").direct_program_index(), None);
    }

    #[test]
    fn leading_exec_tokens_are_environment_assignments() {
        assert!(is_env_assignment("MOZ_X11_EGL=1"));
        assert!(is_env_assignment("_A=1"));
        assert!(!is_env_assignment("kitty"));
        assert!(!is_env_assignment("=1"));
        assert!(!is_env_assignment("1FOO=1"));
        assert!(!is_env_assignment("--url="));
    }

    #[test]
    fn field_codes_are_removed_from_the_exec_line() {
        assert_eq!(strip_field_codes("zen-bin %u"), "zen-bin");
        assert_eq!(strip_field_codes("nemo %U"), "nemo");
        assert_eq!(strip_field_codes("discord --url -- %u"), "discord --url --");
    }

    #[test]
    fn exec_is_split_into_argv_without_a_shell() {
        assert_eq!(split_exec("kitty"), ["kitty"]);
        assert_eq!(
            split_exec("/opt/zen-browser-bin/zen-bin --new-window"),
            ["/opt/zen-browser-bin/zen-bin", "--new-window"]
        );
        assert_eq!(
            split_exec(r#"app --name "two words" 'one more'"#),
            ["app", "--name", "two words", "one more"]
        );
        assert_eq!(
            split_exec(r"app path\ with\ spaces"),
            ["app", "path with spaces"]
        );
        assert!(split_exec("   ").is_empty());
    }

    #[test]
    fn magnification_peaks_on_the_cursor_and_tapers_to_zero() {
        assert!((magnify(0.0, 100.0) - 1.0).abs() < 1e-6);
        assert!(magnify(25.0, 100.0) > magnify(75.0, 100.0));
        assert_eq!(magnify(100.0, 100.0), 0.0);
        assert_eq!(magnify(400.0, 100.0), 0.0);
        assert_eq!(magnify(10.0, 0.0), 0.0);
    }

    #[test]
    fn layout_centres_the_resting_row_and_grows_near_the_cursor() {
        let pad = config::DOCK_PADDING;
        let icon = config::DOCK_ICON_SIZE;
        let gap = config::DOCK_ICON_GAP;
        let max = config::DOCK_ICON_MAX.max(config::DOCK_ICON_SIZE);
        let mut pane = DockPane::default();
        pane.win_h = max + 2 * pad + config::DOCK_LAUNCH_BOUNCE;
        pane.bg_h = icon + 2 * pad; // equal padding on all sides
        pane.items = (0..3)
            .map(|i| DockItem {
                kind: ItemKind::Pinned(i),
                pinned_index: None,
                icon: None,
                hidden: false,
                running: false,
                focused: false,
                urgent: false,
                size: 0.0,
                x: 0.0,
            })
            .collect();
        pane.cursor_x = None;
        assert!(pane.layout(500, 1920));
        // The window is centred on the monitor by update_dock_window; mirror
        // that here so layout-only assertions can mix screen and window space.
        pane.win_x = 500 - pane.win_w / 2;
        // Resting row: every icon the base size, anchored to the monitor
        // centre, with the window exactly the row plus padding.
        let row_w: f32 = 3.0 * icon as f32 + 2.0 * gap as f32;
        let row_left_screen = 500.0 - row_w / 2.0;
        assert!((pane.items[0].x - pad as f32).abs() < 0.001);
        assert!((pane.items[1].x - (pad + icon + gap) as f32).abs() < 0.001);
        assert!((pane.items[0].size - icon as f32).abs() < 0.001);
        assert!(
            (pane.win_x as f32 + pane.items[0].x - row_left_screen).abs() < pad as f32,
            "window centre stays on the monitor centre"
        );
        // Background is bottom-aligned: bg_y = win_h - bg_h.
        let (px, py, pw, ph) = pane.panel;
        assert_eq!(pw, row_w as i32 + 2 * pad);
        assert_eq!(ph, icon + 2 * pad);
        assert_eq!(px, 0);
        assert_eq!(py, pane.win_h - pane.bg_h);

        // Cursor over the middle icon: it grows upward, the row stays anchored
        // to the monitor centre and the background height never changes.
        pane.cursor_x = Some(pane.items[1].x + icon as f32 / 2.0 + pane.win_x as f32);
        pane.magnify = 1.0;
        assert!(pane.layout(500, 1920));
        assert!((pane.items[1].size - max as f32).abs() < 0.5);
        assert!(pane.items[0].size < pane.items[1].size);
        let total: f32 =
            pane.items.iter().map(|i| i.size).sum::<f32>() + 2.0 * gap as f32;
        assert!((total - (pane.panel.2 as f32 - 2.0 * pad as f32)).abs() < 2.0);
        assert_eq!(pane.panel.3, icon + 2 * pad);
        assert_eq!(pane.panel.1, pane.win_h - pane.bg_h);
    }

    #[test]
    fn only_window_slots_animate_in_on_entry() {
        // Pinned launchers are always part of the resting dock row; spawning a
        // window (including a second window for an already pinned app) is what
        // rises into place.
        assert!(!ItemKind::Pinned(0).enters());
        assert!(!ItemKind::Pinned(3).enters());
        assert!(ItemKind::Window(7).enters());
    }

    #[test]
    fn first_window_of_a_pinned_app_keeps_the_launcher_slot() {
        let item = |kind, pinned_index| DockItem {
            kind,
            pinned_index,
            icon: None,
            hidden: false,
            running: true,
            focused: false,
            urgent: false,
            size: 0.0,
            x: 0.0,
        };
        let launcher = item(ItemKind::Pinned(2), None);
        let first = item(ItemKind::Window(10), Some(2));
        assert!(replaces_launcher(&first, &[launcher.clone()]));
        // A second window appears beside the existing window icon and rises.
        let second = item(ItemKind::Window(11), Some(2));
        let existing = item(ItemKind::Window(10), Some(2));
        assert!(!replaces_launcher(&second, &[existing]));
        // Non-pinned apps have no launcher slot to take over.
        let other = item(ItemKind::Window(12), None);
        assert!(!replaces_launcher(&other, &[launcher]));
    }

    #[test]
    fn last_window_of_a_pinned_app_hands_back_to_the_launcher() {
        let item = |kind, pinned_index| DockItem {
            kind,
            pinned_index,
            icon: None,
            hidden: false,
            running: true,
            focused: false,
            urgent: false,
            size: 0.0,
            x: 0.0,
        };
        let last = item(ItemKind::Window(10), Some(2));
        assert!(replaced_by_launcher(
            &last,
            &[ItemKind::Pinned(2), ItemKind::Pinned(0)]
        ));
        // With another window still open the icon really leaves the row.
        assert!(!replaced_by_launcher(
            &last,
            &[ItemKind::Window(11), ItemKind::Pinned(0)]
        ));
        // Non-pinned windows have no launcher to hand back to.
        let other = item(ItemKind::Window(12), None);
        assert!(!replaced_by_launcher(&other, &[ItemKind::Pinned(0)]));
    }

    #[test]
    fn adding_a_slot_slides_the_pill_and_neighbours_from_the_old_layout() {
        let pad = config::DOCK_PADDING;
        let icon = config::DOCK_ICON_SIZE;
        let max = config::DOCK_ICON_MAX.max(config::DOCK_ICON_SIZE);
        let mut pane = DockPane::default();
        pane.win_h = max + 2 * pad + config::DOCK_LAUNCH_BOUNCE;
        pane.bg_h = icon + 2 * pad;
        let item = |kind, running| DockItem {
            kind,
            pinned_index: None,
            icon: None,
            hidden: false,
            running,
            focused: false,
            urgent: false,
            size: 0.0,
            x: 0.0,
        };
        // Lay out a one-slot row first.
        pane.set_items(vec![item(ItemKind::Pinned(0), false)]);
        pane.layout(500, 1920);
        let old_w = pane.win_w;
        let old_center = pane.items[0].x + pane.items[0].size / 2.0 - old_w as f32 / 2.0;

        // Adding a window icon starts a slide captured from that layout.
        pane.set_items(vec![
            item(ItemKind::Pinned(0), false),
            item(ItemKind::Window(9), true),
        ]);
        let slide = pane.slide.as_ref().expect("row change starts a slide");
        assert_eq!(slide.from_width, old_w);
        assert!((slide.from_centers[0].1 - old_center).abs() < 0.001);
        assert!(!slide.finished(Instant::now()));

        // At the start of the slide the pill is still at its old width, then it
        // reaches the new target once the animation is done.
        pane.layout(500, 1920);
        assert!(pane.slide.is_some());
        assert!((pane.win_w - old_w).abs() <= 2);
        if let Some(slide) = pane.slide.as_mut() {
            slide.started -= Duration::from_millis(config::DOCK_SLIDE_MS + 5);
        }
        pane.layout(500, 1920);
        assert!(pane.slide.is_none());
        assert_eq!(pane.win_w, pane.resting_width());
    }

    #[test]
    fn signature_changes_on_icon_state_and_cursor_but_not_identity() {
        let mut pane = DockPane::default();
        let item = |hidden| DockItem {
            kind: ItemKind::Window(7),
            pinned_index: None,
            icon: None,
            hidden,
            running: true,
            focused: false,
            urgent: false,
            size: 44.0,
            x: 0.0,
        };
        assert!(pane.set_items(vec![item(false)]));
        assert!(!pane.set_items(vec![item(false)]));
        assert!(pane.set_items(vec![item(true)]));
        assert!(pane.set_cursor(Some(42.4)));
        assert!(!pane.set_cursor(Some(42.2)));
    }

    #[test]
    fn panel_fill_is_quarter_opaque_black() {
        let px = panel_pixels(2, 2);
        assert_eq!(px.len(), 4);
        // Every pixel is the same premultiplied ARGB black wash.
        assert!(px.iter().all(|p| *p == px[0]));
        let alpha = (px[0] >> 24) & 0xff;
        assert!((alpha as i32 - 64).abs() <= 1, "alpha is ~25% of 255");
        // Black stays black when premultiplied.
        assert_eq!((px[0] >> 16) & 0xff, 0);
        assert_eq!((px[0] >> 8) & 0xff, 0);
        assert_eq!(px[0] & 0xff, 0);
    }

    #[test]
    fn indicator_dot_is_opaque_at_center_and_fades_at_edges() {
        let px = indicator_pixels(7, [255, 0, 0, 255]);
        let alpha = |x: u32, y: u32| (px[(y * 7 + x) as usize] >> 24) & 0xff;
        assert_eq!(alpha(3, 3), 255);
        assert_eq!(alpha(0, 0), 0);
    }

    #[test]
    fn cubic_bezier_matches_css_endpoints_and_is_monotonic() {
        let up = |x| cubic_bezier(0.0, 0.5, 0.5, 1.0, x);
        let down = |x| cubic_bezier(0.5, 0.0, 1.0, 0.5, x);
        assert!(up(0.0).abs() < 1e-6);
        assert!((up(1.0) - 1.0).abs() < 1e-6);
        assert!(down(0.0).abs() < 1e-6);
        assert!((down(1.0) - 1.0).abs() < 1e-6);
        let mut prev = -1.0;
        for i in 0..=20 {
            let y = up(i as f32 / 20.0);
            assert!(y >= prev - 1e-4, "up curve regressed at {i}");
            prev = y;
        }
    }

    #[test]
    fn launch_bounce_moves_up_then_returns_to_baseline() {
        let started = Instant::now();
        let anim = LaunchAnim {
            idx: 0,
            started,
        };
        let amp = config::DOCK_LAUNCH_BOUNCE as f32;
        assert!(anim.offset(started).abs() < 0.01);
        let top = anim.offset(started + Duration::from_millis(config::DOCK_LAUNCH_UP_MS));
        assert!((top + amp).abs() < 1.0, "reaches the top of the bounce");
        let cycle = Duration::from_millis(
            config::DOCK_LAUNCH_UP_MS + config::DOCK_LAUNCH_DOWN_MS,
        );
        assert!(anim.offset(started + cycle).abs() < 1.0);
    }

    #[test]
    fn enter_animation_rises_from_below_and_finishes() {
        let started = Instant::now();
        let anim = EnterAnim {
            kind: ItemKind::Pinned(0),
            started,
        };
        let max_h = config::DOCK_ICON_SIZE + 2 * config::DOCK_PADDING;
        let delay = Duration::from_millis(config::DOCK_ENTER_DELAY_MS);
        // It starts fully below the dock, and stays there during the delay so
        // the background is on screen first.
        assert!(anim.offset(started, max_h) >= max_h as f32 - 0.01);
        assert!(anim.offset(started + delay, max_h) >= max_h as f32 - 0.01);
        assert!(!anim.finished(started));
        let end = started + delay + Duration::from_millis(config::DOCK_ENTER_MS);
        assert!(anim.offset(end, max_h).abs() < 1.0);
        assert!(anim.finished(end));
    }

    #[test]
    fn exit_animation_drops_down_and_fades_out() {
        let started = Instant::now();
        let anim = ExitAnim {
            item: DockItem {
                kind: ItemKind::Window(7),
                pinned_index: None,
                icon: None,
                hidden: false,
                running: true,
                focused: false,
                urgent: false,
                size: config::DOCK_ICON_SIZE as f32,
                x: 0.0,
            },
            center_offset: 0.0,
            started,
        };
        assert!(anim.offset(started).abs() < 0.01);
        assert!((anim.alpha(started) - 1.0).abs() < 0.01);
        assert!(!anim.finished(started));
        let end = started + Duration::from_millis(config::DOCK_EXIT_MS);
        assert!((anim.offset(end) - config::DOCK_EXIT_DROP as f32).abs() < 1.0);
        assert!(anim.alpha(end).abs() < 0.01);
        assert!(anim.finished(end));

        // Offset only ever moves down and the icon only ever gets fainter.
        let mut prev_offset = 0.0;
        let mut prev_alpha = 1.0;
        for i in 0..=10 {
            let at = started + Duration::from_millis(config::DOCK_EXIT_MS * i as u64 / 10);
            let offset = anim.offset(at);
            let alpha = anim.alpha(at);
            assert!(offset >= prev_offset - 1e-3, "offset moved back up at {i}");
            assert!(alpha <= prev_alpha + 1e-3, "alpha rose at {i}");
            prev_offset = offset;
            prev_alpha = alpha;
        }
    }

    #[test]
    fn press_animation_eases_down_then_springs_back() {
        let started = Instant::now();
        let down = PressAnim::down(ItemKind::Pinned(0), started, 1.0);
        assert!((down.scale(started) - 1.0).abs() < 1e-3);
        let held_at = started + Duration::from_millis(config::DOCK_PRESS_DOWN_MS);
        assert!((down.scale(held_at) - config::DOCK_PRESS_SCALE).abs() < 1e-3);
        assert!(down.finished(held_at));
        // Releasing from the pressed pose returns to full scale.
        let up = down.release(held_at);
        assert!((up.scale(held_at) - config::DOCK_PRESS_SCALE).abs() < 1e-3);
        let end = started
            + Duration::from_millis(config::DOCK_PRESS_DOWN_MS + config::DOCK_PRESS_UP_MS);
        assert!((up.scale(end) - 1.0).abs() < 1e-3);
        assert!(up.finished(end));
        // The spring-back is not allowed to stay shrunken or jump far past
        // full size.
        let mid = up.scale(held_at + Duration::from_millis(config::DOCK_PRESS_UP_MS / 2));
        assert!(mid >= config::DOCK_PRESS_SCALE - 1e-3);
        assert!(mid <= 1.05);
    }

    #[test]
    fn keep_open_zone_covers_the_larger_trigger_and_clamps_to_the_monitor() {
        let extra = config::DOCK_TRIGGER_EXTRA_W;
        let mut pane = DockPane::default();
        pane.win_x = 400;
        pane.win_y = 900;
        pane.win_w = 300;
        // Monitor spans x = 0..1920 with its bottom edge at 1080.
        assert!(pane.keep_open_at(0, 1920, 1080, 400, 950));
        assert!(pane.keep_open_at(0, 1920, 1080, 400 - extra, 950));
        assert!(!pane.keep_open_at(0, 1920, 1080, 400 - extra - 1, 950));
        assert!(pane.keep_open_at(0, 1920, 1080, 700 + extra - 1, 950));
        assert!(!pane.keep_open_at(0, 1920, 1080, 700 + extra, 950));
        assert!(!pane.keep_open_at(0, 1920, 1080, 500, 899));
        assert!(!pane.keep_open_at(0, 1920, 1080, 500, 1080));
        // The zone never extends past the monitor's own edges.
        pane.win_x = 10;
        assert!(pane.keep_open_at(0, 400, 1080, 0, 950));
        assert!(!pane.keep_open_at(0, 400, 1080, 400, 950));
    }

    #[test]
    fn magnify_ramps_up_then_down_without_snapping() {
        let t0 = Instant::now();
        let mut pane = DockPane::default();
        assert_eq!(pane.magnify, 0.0);
        pane.set_pointer_inside(true, t0);
        assert!(pane.step_magnify(t0), "ramp starts immediately");
        assert!(pane.step_magnify(t0 + Duration::from_millis(80)));
        assert!(
            pane.magnify > 0.0 && pane.magnify < 1.0,
            "mid-ramp is between rest and full"
        );
        assert!(!pane.step_magnify(t0 + MagnifyAnim::DURATION));
        assert!((pane.magnify - 1.0).abs() < 1e-3);
        // Leaving ramps back down to rest.
        let t1 = t0 + Duration::from_secs(1);
        pane.set_pointer_inside(false, t1);
        assert!(pane.step_magnify(t1 + Duration::from_millis(80)));
        assert!(pane.magnify < 1.0 && pane.magnify > 0.0);
        assert!(!pane.step_magnify(t1 + MagnifyAnim::DURATION));
        assert!(pane.magnify.abs() < 1e-3);
    }

    #[test]
    fn class_matching_is_case_insensitive_for_instance_or_class() {
        let app = &config::DOCK_APPS[0];
        assert!(app.classes.iter().any(|c| *c == "navigator" || *c == "zen"));
        // The helper lives in wm; here only check the configured aliases.
        let discord = config::DOCK_APPS
            .iter()
            .find(|a| a.desktop == "discord-phoenix.desktop")
            .expect("Discord Phoenix is pinned");
        assert!(
            discord
                .classes
                .iter()
                .any(|c| c.eq_ignore_ascii_case("com.discord.libdiscord"))
        );
    }

    #[test]
    fn pinned_commands_match_the_dock_launch_choice() {
        let zen = config::DOCK_APPS
            .iter()
            .find(|a| a.desktop == "zen.desktop")
            .expect("Zen is pinned");
        let zen_cmd = zen.command.expect("Zen has a command override");
        assert!(zen_cmd.contains("MOZ_X11_EGL=1"));
        assert!(zen_cmd.contains("MOZ_USE_XINPUT2=1"));
        assert!(zen_cmd.ends_with("zen-browser"));
        assert!(!zen.launcher_only_when_closed);

        let kitty = config::DOCK_APPS
            .iter()
            .find(|a| a.desktop == "kitty.desktop")
            .expect("kitty is pinned");
        assert_eq!(kitty.command, Some("kitty -1"));
        assert!(!kitty.launcher_only_when_closed);

        // Discord hides its launcher once a window is open anywhere.
        let discord = config::DOCK_APPS
            .iter()
            .find(|a| a.desktop == "discord-phoenix.desktop")
            .expect("Discord Phoenix is pinned");
        assert!(discord.launcher_only_when_closed);
    }
}
