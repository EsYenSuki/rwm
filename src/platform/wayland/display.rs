//! Smithay display server setup.
//!
//! Creates the Wayland listening socket inside a private temporary directory
//! (never mutating `WAYLAND_DISPLAY` or `XDG_RUNTIME_DIR`) and initializes the
//! compositor state.
//!
//! `wayland_server::Display::new()` creates an anonymous display with **no**
//! listening socket.  A real socket is created with
//! `ListeningSocket::bind_absolute()`, registered as a calloop source, and
//! connections are accepted via `.accept()` → `DisplayHandle::insert_client()`.
//!
//! Smithay's `Display<D>` does **not** store `D` internally — `D` is passed
//! to `dispatch_clients(&mut D)` so the compositor owns the state separately.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use smithay::backend::input::{ButtonState, KeyState, Axis as SmithayAxis, AxisSource as SmithayAxisSource};
use smithay::input::keyboard::{FilterResult, Keycode, ModifiersState, XkbConfig};
use smithay::input::pointer::{AxisFrame, ButtonEvent, MotionEvent};
use smithay::input::{Seat, SeatState};
use smithay::output::Output;
use smithay::utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER};
use smithay::wayland::shell::xdg::{PopupSurface, PositionerState, ToplevelSurface};
use smithay::wayland::compositor;
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason, ObjectId};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, Display, DisplayHandle, ListeningSocket, Resource};

use crate::core::actions::{Action, Key, MOD_1, MOD_4, MOD_CONTROL, MOD_SHIFT};
use crate::core::geometry::{Gaps, Rect};
use crate::core::tree::LeafId;
use crate::core::workspace::Workspace;

/// Keyboard repeat delay (ms) and rate (keys per second) for the seat.
const REPEAT_DELAY_MS: i32 = 200;
const REPEAT_RATE: i32 = 25;

/// Synthetic or device input delivered to the seat on the loop thread.
/// `keycode` is an XKB keycode (evdev + 8), the typed `Keycode` Smithay's seat
/// API consumes.  Raw evdev codes are converted once by [`evdev_key_event`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SeatInput {
    Key { keycode: Keycode, pressed: bool, time: u32 },
    PointerMotion { x: f64, y: f64, time: u32 },
    PointerButton { button: u32, pressed: bool, time: u32 },
    PointerAxis {
        source: u32,   // AxisSource enum value (wire-compatible)
        vertical: f64,  // raw scroll value on vertical axis
        horizontal: f64, // raw scroll value on horizontal axis
        v120: Option<(i32, i32)>,
        stop_vertical: bool,
        stop_horizontal: bool,
        time: u32,
    },
}

/// Offset between a Linux evdev `KEY_*` code and its XKB keycode.
const EVDEV_TO_XKB_OFFSET: u32 = 8;

/// Seat key event from a raw evdev code (`KEY_TAB` = 15, `KEY_LEFTALT` = 56).
/// The offset is applied here and nowhere else.
pub fn evdev_key_event(code: u32, pressed: bool, time: u32) -> SeatInput {
    SeatInput::Key {
        keycode: Keycode::new(code.saturating_add(EVDEV_TO_XKB_OFFSET)),
        pressed,
        time,
    }
}

/// Fixed virtual output size.  There is no EDID, connector or mode discovery
/// yet; real outputs arrive with the DRM/KMS phase.
const OUTPUT_W: u32 = 1920;
const OUTPUT_H: u32 = 1080;

/// Most recent lifecycle events kept for diagnostics.  Counters are exact;
/// the history is bounded so long-running sessions do not grow memory.
const EVENT_HISTORY: usize = 256;

// ─── Lifecycle tracking ────────────────────────────────────────────────────

/// Explicit observable protocol/lifecycle transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleEvent {
    ClientInitialized,
    ClientDisconnected,
    ToplevelCreated,
    ConfigureSent,
    ConfigureAcked,
    ShmBufferAttached,
    SurfaceMapped,
    SurfaceUnmapped,
    ToplevelDestroyed,
    SurfaceDestroyed,
    PopupCreated,
    PopupDismissed,
    PopupDestroyed,
}

/// Point-in-time snapshot of the compositor's lifecycle counters and events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleSnapshot {
    pub clients_initialized: usize,
    pub clients_disconnected: usize,
    pub active_clients: usize,
    pub toplevels_created: usize,
    pub configures_sent: usize,
    pub configures_acked: usize,
    pub shm_buffers_attached: usize,
    pub surfaces_mapped: usize,
    pub surfaces_unmapped: usize,
    pub toplevels_destroyed: usize,
    pub surfaces_destroyed: usize,
    pub popups_created: usize,
    pub popups_dismissed: usize,
    pub popups_destroyed: usize,
    /// Buffer size of the most recent surface map, as the server observed it.
    pub last_mapped_size: Option<(i32, i32)>,
    /// Most recent `EVENT_HISTORY` events, oldest first.
    pub events: Vec<LifecycleEvent>,
}

#[derive(Debug, Default)]
struct LifecycleInner {
    clients_initialized: usize,
    clients_disconnected: usize,
    active_clients: usize,
    toplevels_created: usize,
    configures_sent: usize,
    configures_acked: usize,
    shm_buffers_attached: usize,
    surfaces_mapped: usize,
    surfaces_unmapped: usize,
    toplevels_destroyed: usize,
    surfaces_destroyed: usize,
    popups_created: usize,
    popups_dismissed: usize,
    popups_destroyed: usize,
    last_mapped_size: Option<(i32, i32)>,
    events: VecDeque<LifecycleEvent>,
}

/// Shared tracker used both by `RwmState` and per-client `RwmClientData`.
#[derive(Debug, Default)]
pub struct LifecycleTracker {
    inner: Mutex<LifecycleInner>,
}

impl LifecycleTracker {
    pub fn new() -> Self {
        Self::default()
    }

    fn record(&self, event: LifecycleEvent) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        match event {
            LifecycleEvent::ClientInitialized => {
                inner.clients_initialized += 1;
                inner.active_clients += 1;
            }
            LifecycleEvent::ClientDisconnected => {
                inner.clients_disconnected += 1;
                inner.active_clients = inner.active_clients.saturating_sub(1);
            }
            LifecycleEvent::ToplevelCreated => inner.toplevels_created += 1,
            LifecycleEvent::ConfigureSent => inner.configures_sent += 1,
            LifecycleEvent::ConfigureAcked => inner.configures_acked += 1,
            LifecycleEvent::ShmBufferAttached => inner.shm_buffers_attached += 1,
            LifecycleEvent::SurfaceMapped => inner.surfaces_mapped += 1,
            LifecycleEvent::SurfaceUnmapped => inner.surfaces_unmapped += 1,
            LifecycleEvent::ToplevelDestroyed => inner.toplevels_destroyed += 1,
            LifecycleEvent::SurfaceDestroyed => inner.surfaces_destroyed += 1,
            LifecycleEvent::PopupCreated => inner.popups_created += 1,
            LifecycleEvent::PopupDismissed => inner.popups_dismissed += 1,
            LifecycleEvent::PopupDestroyed => inner.popups_destroyed += 1,
        }
        if inner.events.len() == EVENT_HISTORY {
            inner.events.pop_front();
        }
        inner.events.push_back(event);
    }

    fn record_mapped_size(&self, size: (i32, i32)) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.last_mapped_size = Some(size);
    }

    pub fn snapshot(&self) -> LifecycleSnapshot {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        LifecycleSnapshot {
            clients_initialized: inner.clients_initialized,
            clients_disconnected: inner.clients_disconnected,
            active_clients: inner.active_clients,
            toplevels_created: inner.toplevels_created,
            configures_sent: inner.configures_sent,
            configures_acked: inner.configures_acked,
            shm_buffers_attached: inner.shm_buffers_attached,
            surfaces_mapped: inner.surfaces_mapped,
            surfaces_unmapped: inner.surfaces_unmapped,
            toplevels_destroyed: inner.toplevels_destroyed,
            surfaces_destroyed: inner.surfaces_destroyed,
            popups_created: inner.popups_created,
            popups_dismissed: inner.popups_dismissed,
            popups_destroyed: inner.popups_destroyed,
            last_mapped_size: inner.last_mapped_size,
            events: inner.events.iter().copied().collect(),
        }
    }
}

// ─── Per-client data ────────────────────────────────────────────────────────

/// Data Smithay attaches to each connected Wayland client.
pub struct RwmClientData {
    compositor_state: smithay::wayland::compositor::CompositorClientState,
    tracker: Arc<LifecycleTracker>,
}

impl RwmClientData {
    pub fn new(tracker: Arc<LifecycleTracker>) -> Self {
        Self {
            compositor_state: Default::default(),
            tracker,
        }
    }
}

impl std::fmt::Debug for RwmClientData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RwmClientData").finish_non_exhaustive()
    }
}

impl ClientData for RwmClientData {
    fn initialized(&self, _client_id: ClientId) {
        self.tracker.record(LifecycleEvent::ClientInitialized);
    }

    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {
        self.tracker.record(LifecycleEvent::ClientDisconnected);
    }
}

// ─── Compositor state ──────────────────────────────────────────────────────

/// State type that is passed to `Display::dispatch_clients()`.
///
/// Smithay stores client/globals inside the `Display`, but the compositor's
/// own state (compositor, shm, xdg_shell, output, seat) lives here.  The
/// handler trait implementations access it through `&mut self`.
pub struct RwmState {
    xdg_shell: smithay::wayland::shell::xdg::XdgShellState,
    compositor: smithay::wayland::compositor::CompositorState,
    shm: smithay::wayland::shm::ShmState,
    output: smithay::wayland::output::OutputManagerState,
    output_instance: Output,
    seat_state: SeatState<Self>,
    seat: Seat<Self>,
    tracker: Arc<LifecycleTracker>,
    /// Shared tiling membership and focus; leaves are backend-neutral IDs.
    workspace: Workspace,
    /// Maps each toplevel's wl_surface to its shared-core leaf ID.
    leaf_by_surface: HashMap<ObjectId, LeafId>,
    next_leaf: LeafId,
    /// Shared keybindings from `core::actions`, the same table X11 uses.
    bindings: Vec<Key>,
    /// XKB keycodes whose press was consumed by a binding.  Their release is
    /// consumed too, so a client never sees half a key pair.
    intercepted_keys: HashSet<Keycode>,
    /// The single toplevel that owns the output in fullscreen, if any.  The
    /// tiling tree is untouched, so exiting restores the normal layout.
    fullscreen: Option<LeafId>,
    /// Where each popup sits, keyed by its wl_surface: the parent surface and
    /// the positioner geometry relative to the parent's origin.
    popup_placements: HashMap<ObjectId, PopupPlacement>,
    /// Active popup grab: the popup surface and the keyboard focus that was
    /// active before the grab; restored on dismissal or destruction.
    popup_grab: Option<PopupGrab>,
    /// Surfaces that have received `popup_done` from a dismissal, tracked
    /// so that `toplevel_destroyed` does not send duplicate `popup_done` to
    /// already-dismissed child popups.  Cleared when the surface is destroyed.
    dismissed_popup_surfaces: HashSet<ObjectId>,
}

/// Where a popup sits so pointer hit testing can find it.
struct PopupPlacement {
    parent: ObjectId,
    geometry: Rectangle<i32, Logical>,
}

/// Tracks an active xdg-popup grab.  The grabbed popup's surface ID and
/// keyboard focus state that was active before the grab are stored so that
/// keyboard focus can be restored when the grab ends.
struct PopupGrab {
    /// The wl_surface ObjectId of the grabbed popup.
    surface: ObjectId,
    /// Keyboard focus that was active before the grab; restored on dismiss.
    saved_keyboard_focus: Option<WlSurface>,
}

impl RwmState {
    /// Create the compositor state and register all globals.
    pub fn new_with_globals(
        dh: &DisplayHandle,
        tracker: Arc<LifecycleTracker>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let xdg_shell = smithay::wayland::shell::xdg::XdgShellState::new::<RwmState>(dh);
        let compositor = smithay::wayland::compositor::CompositorState::new::<RwmState>(dh);
        let shm = smithay::wayland::shm::ShmState::new::<RwmState>(
            dh,
            vec![
                smithay::reexports::wayland_server::protocol::wl_shm::Format::Argb8888,
                smithay::reexports::wayland_server::protocol::wl_shm::Format::Xrgb8888,
            ],
        );

        let output = Output::new(
            "RWM".into(),
            smithay::output::PhysicalProperties {
                size: (0, 0).into(),
                subpixel: smithay::output::Subpixel::None,
                make: "RWM".into(),
                model: "Virtual".into(),
            },
        );
        output.create_global::<RwmState>(dh);
        output.change_current_state(
            Some(smithay::output::Mode {
                size: (OUTPUT_W as i32, OUTPUT_H as i32).into(),
                refresh: 60000,
            }),
            Some(smithay::utils::Transform::Normal),
            Some(smithay::output::Scale::Integer(1)),
            Some((0, 0).into()),
        );

        let output_manager =
            smithay::wayland::output::OutputManagerState::new_with_xdg_output::<RwmState>(dh);

        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(dh, "default");
        seat.add_keyboard(XkbConfig::default(), REPEAT_DELAY_MS, REPEAT_RATE)
            .map_err(|err| format!("seat keyboard init failed: {err:?}"))?;
        seat.add_pointer();

        Ok(Self {
            xdg_shell,
            compositor,
            shm,
            output: output_manager,
            output_instance: output,
            seat_state,
            seat,
            tracker,
            workspace: Workspace::new(),
            leaf_by_surface: HashMap::new(),
            next_leaf: 1,
            bindings: crate::core::actions::bindings(),
            intercepted_keys: HashSet::new(),
            fullscreen: None,
            popup_placements: HashMap::new(),
            popup_grab: None,
            dismissed_popup_surfaces: HashSet::new(),
        })
    }

    /// Number of tracked xdg_toplevel surfaces.
    pub fn toplevel_count(&self) -> usize {
        self.xdg_shell.toplevel_surfaces().len()
    }

    pub fn output(&self) -> &Output {
        &self.output_instance
    }

    pub fn update_output(&self, mode: smithay::output::Mode, scale: smithay::output::Scale) {
        self.output_instance.change_current_state(
            Some(mode),
            Some(smithay::utils::Transform::Normal),
            Some(scale),
            Some((0, 0).into()),
        );
    }

    pub fn tracker(&self) -> &Arc<LifecycleTracker> {
        &self.tracker
    }

    /// Focused toplevel's shared-core leaf, if any.
    pub fn focused_leaf(&self) -> Option<LeafId> {
        self.workspace.focused()
    }

    /// Toplevel currently owning the output in fullscreen, if any.
    pub fn fullscreen_leaf(&self) -> Option<LeafId> {
        self.fullscreen
    }

    /// Leaf whose surface holds pointer focus, if any.
    pub fn pointer_focus_leaf(&self) -> Option<LeafId> {
        let surface = self.seat.get_pointer()?.current_focus()?;
        self.leaf_by_surface.get(&surface.id()).copied()
    }

    /// Test accessor: whether a popup grab is active.
    #[cfg(test)]
    pub(crate) fn popup_grab_active(&self) -> bool {
        self.popup_grab.is_some()
    }

    /// Test accessor: get the saved keyboard focus from the active popup grab,
    /// if any.  Returns the wl_surface ObjectId of the saved focus surface.
    #[cfg(test)]
    pub(crate) fn grab_saved_kb_focus(&self) -> Option<ObjectId> {
        self.popup_grab.as_ref().and_then(|g| {
            g.saved_keyboard_focus.as_ref().map(|sf| sf.id())
        })
    }

    /// Recompute tiled geometry and send configure only where size or
    /// activation changed.  Configures are queued and flushed by the runtime.
    fn reflow(&mut self) {
        let layout = self.workspace.layout(tiling_area(), &Gaps::default());
        let focused = self.workspace.focused();
        for toplevel in self.xdg_shell.toplevel_surfaces() {
            let Some(&leaf) = self.leaf_by_surface.get(&toplevel.wl_surface().id()) else {
                continue;
            };
            let fullscreen = self.fullscreen == Some(leaf);
            let size = if fullscreen {
                let area = tiling_area();
                Some((area.w as i32, area.h as i32))
            } else {
                layout
                    .iter()
                    .find(|(id, _)| *id == leaf)
                    .map(|(_, rect)| (rect.w as i32, rect.h as i32))
            };
            let activated = focused == Some(leaf);
            toplevel.with_pending_state(|state| {
                use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
                state.size = size.map(Into::into);
                if activated {
                    state.states.set(xdg_toplevel::State::Activated);
                } else {
                    state.states.unset(xdg_toplevel::State::Activated);
                }
                if fullscreen {
                    state.states.set(xdg_toplevel::State::Fullscreen);
                } else {
                    state.states.unset(xdg_toplevel::State::Fullscreen);
                }
            });
            if toplevel.send_pending_configure().is_some() {
                self.tracker.record(LifecycleEvent::ConfigureSent);
            }
        }
        self.sync_keyboard_focus();
    }

    /// Puts `leaf` in or out of fullscreen.  Entering replaces any previous
    /// fullscreen leaf, which goes back to its tiled size on the same reflow.
    fn set_fullscreen(&mut self, leaf: LeafId, enabled: bool) {
        let next = if enabled {
            Some(leaf)
        } else if self.fullscreen == Some(leaf) {
            None
        } else {
            return;
        };
        if next != self.fullscreen {
            self.fullscreen = next;
            self.reflow();
        }
    }

    /// Super+F: dismisses any active popup grab, then toggles fullscreen on
    /// the keyboard-focused leaf.  When entering fullscreen the fullscreen
    /// leaf's toplevel receives keyboard focus; when exiting focus returns
    /// to the grab's saved target (or recomputed).
    fn toggle_fullscreen(&mut self) {
        // Dismiss the popup grab first so keyboard focus is restored before
        // the workspace state changes.
        if let Some(grab) = self.popup_grab.take() {
            self.dismiss_grab(grab.surface);
            self.restore_keyboard_focus(grab.saved_keyboard_focus);
        }
        if let Some(leaf) = self.workspace.focused() {
            let enabled = self.fullscreen != Some(leaf);
            self.set_fullscreen(leaf, enabled);
        }
        // After the action, ensure the focused toplevel has keyboard focus.
        self.sync_keyboard_focus();
    }

    /// Hands keyboard focus to the workspace's focused toplevel.  Smithay sends
    /// leave/enter to the clients, and nothing is sent when focus is unchanged.
    fn sync_keyboard_focus(&mut self) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let target = self
            .workspace
            .focused()
            .and_then(|leaf| self.toplevel_for_leaf(leaf))
            .map(|toplevel| toplevel.wl_surface().clone());
        if keyboard.current_focus() != target {
            keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }

    fn toplevel_for_leaf(&self, leaf: LeafId) -> Option<ToplevelSurface> {
        self.xdg_shell
            .toplevel_surfaces()
            .iter()
            .find(|toplevel| self.leaf_by_surface.get(&toplevel.wl_surface().id()) == Some(&leaf))
            .cloned()
    }

    /// Tiled leaf whose rectangle contains `point`, with that rectangle.
    /// Untiled (transient) toplevels have no rectangle and are not hit-tested.
    fn leaf_at(&self, point: Point<f64, Logical>) -> Option<(LeafId, Rect)> {
        let contains = |rect: &Rect| {
            let (x0, y0) = (rect.x as f64, rect.y as f64);
            let (x1, y1) = (x0 + rect.w as f64, y0 + rect.h as f64);
            point.x >= x0 && point.x < x1 && point.y >= y0 && point.y < y1
        };
        if let Some(leaf) = self.fullscreen {
            let area = tiling_area();
            return contains(&area).then_some((leaf, area));
        }
        self.workspace
            .layout(tiling_area(), &Gaps::default())
            .into_iter()
            .find(|(_, rect)| contains(rect))
    }

    /// Pointer focus for `point`: the surface and its origin in compositor space.
    /// Mapped popups are hit before tiles; the topmost popup is the last created.
    fn surface_at(&self, point: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if let Some(hit) = self.popup_at(point) {
            return Some(hit);
        }
        let (leaf, rect) = self.leaf_at(point)?;
        let surface = self.toplevel_for_leaf(leaf)?.wl_surface().clone();
        Some((surface, (rect.x as f64, rect.y as f64).into()))
    }

    /// Topmost mapped popup containing `point`, with its origin in compositor
    /// space.  The popup's parent must be a tiled toplevel with a known origin.
    fn popup_at(&self, point: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        self.xdg_shell
            .popup_surfaces()
            .iter()
            .rev()
            .find_map(|popup| {
                let wl = popup.wl_surface();
                let placement = self.popup_placements.get(&wl.id())?;
                if !surface_has_buffer(wl) {
                    return None;
                }
                let leaf = self.leaf_by_surface.get(&placement.parent)?;
                let (_, parent_rect) = self
                    .workspace
                    .layout(tiling_area(), &Gaps::default())
                    .into_iter()
                    .find(|(id, _)| id == leaf)?;
                let origin = (
                    (parent_rect.x + placement.geometry.loc.x) as f64,
                    (parent_rect.y + placement.geometry.loc.y) as f64,
                );
                let (x0, y0) = origin;
                let x1 = x0 + placement.geometry.size.w as f64;
                let y1 = y0 + placement.geometry.size.h as f64;
                let inside = point.x >= x0 && point.x < x1 && point.y >= y0 && point.y < y1;
                inside.then(|| (wl.clone(), origin.into()))
            })
    }

    /// Restore keyboard focus to a saved surface (or clear it if None).  Used
    /// when a popup grab ends so the previously focused surface regains focus.
    fn restore_keyboard_focus(&mut self, saved_focus: Option<WlSurface>) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        if keyboard.current_focus() == saved_focus {
            return; // nothing to do
        }
        // Try the saved surface first, but only if it is still alive and
        // has a buffer — otherwise the focus becomes stale.
        if let Some(ref sf) = saved_focus {
            let alive = self.xdg_shell.toplevel_surfaces().iter().any(|t| t.wl_surface() == sf)
                || self.xdg_shell.popup_surfaces().iter().any(|p| p.wl_surface() == sf);
            if alive && surface_has_buffer(sf) {
                keyboard.set_focus(self, Some(sf.clone()), SERIAL_COUNTER.next_serial());
                return;
            }
        }
        // Fallback: recompute focused leaf's toplevel.
        let target = self
            .workspace
            .focused()
            .and_then(|leaf| self.toplevel_for_leaf(leaf))
            .map(|toplevel| toplevel.wl_surface().clone());
        if keyboard.current_focus() != target {
            keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }

    /// Dismiss the active popup grab, if any, exactly once.  Sends
    /// `popup_done` to the popup's surface and records `PopupDismissed`.
    /// Does nothing when there is no active grab or the popup is already
    /// gone.  Accepts the grabbed surface ID directly so callers that have
    /// already taken the grab from `self` can still use this helper.
    fn dismiss_grab(&mut self, grab_surface: ObjectId) {
        // Record the surface so toplevel_destroyed skips it in the children
        // loop (avoiding duplicate popup_done).
        self.dismissed_popup_surfaces.insert(grab_surface.clone());
        let popup = self.xdg_shell
            .popup_surfaces()
            .iter()
            .find(|p| p.wl_surface().id() == grab_surface);
        if let Some(popup) = popup {
            popup.send_popup_done();
        }
        self.tracker.record(LifecycleEvent::PopupDismissed);
    }

    /// Keyboard input.  Bound keys whose action is supported by Wayland run
    /// their shared action and are never forwarded to the client; a bound
    /// press also swallows its release.  Unsupported actions are forwarded
    /// to the client so they are not silently dropped.
    pub fn key_input(&mut self, keycode: Keycode, pressed: bool, time: u32) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let state = if pressed { KeyState::Pressed } else { KeyState::Released };
        let serial = SERIAL_COUNTER.next_serial();
        let outcome = keyboard.input(
            self,
            keycode,
            state,
            serial,
            time,
            |rwm, mods, keysym| {
                if !pressed {
                    return if rwm.intercepted_keys.remove(&keycode) {
                        FilterResult::Intercept(None)
                    } else {
                        FilterResult::Forward
                    };
                }
                let sym = keysym.raw_latin_sym_or_raw_current_sym().map(|sym| sym.raw());
                let mask = modifier_mask(mods);
                let action = sym.and_then(|sym| {
                    rwm.bindings
                        .iter()
                        .find(|key| key.keysym == sym && key.mods == mask)
                        .map(|key| key.action)
                });
                // Only intercept keys that trigger actions supported by this
                // Wayland implementation.  Unsupported actions (View, Tag,
                // Spawn, …) are forwarded to the client so they are not
                // silently dropped.
                match action {
                    Some(action) if action.is_wayland_supported() => {
                        rwm.intercepted_keys.insert(keycode);
                        FilterResult::Intercept(Some(action))
                    }
                    _ => FilterResult::Forward,
                }
            },
        );
        if let Some(Some(action)) = outcome {
            self.run_action(action);
        }
    }

    /// Runs a bound action through shared workspace state.  Actions Wayland
    /// does not implement yet are consumed rather than forwarded.
    fn run_action(&mut self, action: Action) {
        match action {
            Action::FocusStack(delta) => {
                // Dismiss any active popup grab before reconfiguring workspace
                // focus so that keyboard focus does not leak to the popup.
                if let Some(grab) = self.popup_grab.take() {
                    self.dismiss_grab(grab.surface);
                    self.restore_keyboard_focus(grab.saved_keyboard_focus);
                }
                if self.workspace.focus_step(delta) {
                    self.reflow();
                }
                // Ensure the new focused toplevel receives keyboard focus.
                self.sync_keyboard_focus();
            }
            Action::ToggleFullScreen => {
                // Dismiss popup grab before toggling fullscreen.
                if let Some(grab) = self.popup_grab.take() {
                    self.dismiss_grab(grab.surface);
                    self.restore_keyboard_focus(grab.saved_keyboard_focus);
                }
                self.toggle_fullscreen();
            }
            Action::KillClient => {
                if let Some(toplevel) = self
                    .workspace
                    .focused()
                    .and_then(|leaf| self.toplevel_for_leaf(leaf))
                {
                    toplevel.send_close();
                }
            }
            _ => {}
        }
    }

    /// Serial of the seat pointer's active grab (a held button press), if any.
    #[cfg(test)]
    pub fn pointer_grab_serial(&self) -> Option<u32> {
        let pointer = self.seat.get_pointer()?;
        pointer.with_grab(|serial, _| u32::from(serial))
    }

    pub fn pointer_motion(&mut self, x: f64, y: f64, time: u32) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let location: Point<f64, Logical> = (x, y).into();
        let focus = self.surface_at(location);
        let serial: smithay::utils::Serial = SERIAL_COUNTER.next_serial();
        // Don't dismiss popup grabs on motion alone — only on outside
        // button press (see pointer_button).  Motion is needed for the
        // PopupPointerGrab default behavior in Smithay's seat code, but
        // for explicit-grab validation we rely on the button handler.
        pointer.motion(self, focus, &MotionEvent { location, serial, time });
        pointer.frame(self);
    }

    /// Pointer button.  A press on a tiled toplevel focuses it through the
    /// shared workspace, then the button is delivered to the pointer focus.
    pub fn pointer_button(&mut self, button: u32, pressed: bool, time: u32) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if pressed {
            let loc = pointer.current_location();
            let hit = self.surface_at(loc);
            // A press outside the grabbed popup dismisses the grab, once:
            // `take` clears it, so later presses find no grab.
                if let Some(grab) = self.popup_grab.take() {
                    let inside_grab = hit.as_ref().is_some_and(|(s, _)| s.id() == grab.surface);
                    if inside_grab {
                        self.popup_grab = Some(grab);
                    } else {
                        // Use the idempotent helper to send popup_done once.
                        self.dismiss_grab(grab.surface);
                        // Restore the keyboard focus that was active before the grab.
                        self.restore_keyboard_focus(grab.saved_keyboard_focus);
                    }
                }

            // A press over a popup belongs to the popup; only a press over a
            // tile moves workspace focus.
            if self.popup_at(loc).is_none() {
                if let Some((leaf, _)) = self.leaf_at(loc) {
                    if self.workspace.focus(leaf) {
                        self.reflow();
                    }
                }
            }
        }
        let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
        let serial: smithay::utils::Serial = SERIAL_COUNTER.next_serial();
        pointer.button(self, &ButtonEvent { serial, time, button, state });
        pointer.frame(self);
    }

    /// Pointer axis/scroll.  Axis events are delivered to the current pointer
    /// focus (the surface under the cursor).  This does not affect keyboard
    /// focus or selection; scroll is purely the pointer's concern.
    pub fn pointer_axis(
        &mut self,
        source: SmithayAxisSource,
        vertical: f64,
        horizontal: f64,
        v120: Option<(i32, i32)>,
        stop_vertical: bool,
        stop_horizontal: bool,
        time: u32,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let mut frame = AxisFrame::new(time).source(source);
        if vertical != 0.0 {
            frame = frame.value(SmithayAxis::Vertical, vertical);
        }
        if horizontal != 0.0 {
            frame = frame.value(SmithayAxis::Horizontal, horizontal);
        }
        if let Some((h, v)) = v120 {
            if h != 0 {
                frame = frame.v120(SmithayAxis::Horizontal, h);
            }
            if v != 0 {
                frame = frame.v120(SmithayAxis::Vertical, v);
            }
        }
        if stop_vertical {
            frame = frame.stop(SmithayAxis::Vertical);
        }
        if stop_horizontal {
            frame = frame.stop(SmithayAxis::Horizontal);
        }
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    /// Brings a toplevel's workspace state in line with its buffer and parent.
    /// A buffer adopts the toplevel (adoption focus, on the first map only).
    /// A parentless toplevel is also tiled; a transient one is focusable but
    /// keeps client-chosen geometry.  A null buffer unmaps it entirely.
    /// Reflows only when the workspace changed.
    fn sync_mapping(&mut self, surface: &WlSurface) {
        let Some(&leaf) = self.leaf_by_surface.get(&surface.id()) else {
            return;
        };
        let toplevel = self
            .xdg_shell
            .toplevel_surfaces()
            .iter()
            .find(|toplevel| toplevel.wl_surface() == surface)
            .cloned();
        let Some(toplevel) = toplevel else {
            return;
        };
        let mut changed = false;
        if !surface_has_buffer(surface) {
            if self.fullscreen == Some(leaf) {
                self.fullscreen = None;
                changed = true;
            }
            if self.workspace.unmap(leaf) {
                self.tracker.record(LifecycleEvent::SurfaceUnmapped);
                changed = true;
            }
        } else {
            if self.workspace.adopt(leaf) {
                if let Some(size) = surface_size(surface) {
                    self.tracker.record_mapped_size(size);
                }
                self.tracker.record(LifecycleEvent::SurfaceMapped);
                changed = true;
            }
            let tiled_wanted = toplevel.parent().is_none();
            if tiled_wanted && !self.workspace.is_tiled(leaf) {
                self.workspace.tile(leaf, tiling_area());
                changed = true;
            } else if !tiled_wanted && self.workspace.untile(leaf) {
                changed = true;
            }
        }
        if changed {
            self.reflow();
        }
    }

    /// Positioner geometry relative to the parent, constrained to the output
    /// when the parent's placement is known.
    fn popup_geometry(&self, surface: &PopupSurface, positioner: &PositionerState) -> Rectangle<i32, Logical> {
        let origin = surface
            .get_parent_surface()
            .and_then(|parent| self.leaf_by_surface.get(&parent.id()).copied())
            .and_then(|leaf| {
                self.workspace
                    .layout(tiling_area(), &Gaps::default())
                    .into_iter()
                    .find(|(id, _)| *id == leaf)
                    .map(|(_, rect)| (rect.x, rect.y))
            })
            .unwrap_or((0, 0));
        let target = Rectangle::new(
            (-origin.0, -origin.1).into(),
            (OUTPUT_W as i32, OUTPUT_H as i32).into(),
        );
        positioner.get_unconstrained_geometry(target)
    }

    /// Records where a popup sits so pointer hit testing can find it.  A popup
    /// without a parent surface has no placement and is never hit.
    fn place_popup(&mut self, surface: &PopupSurface, geometry: Rectangle<i32, Logical>) {
        let Some(parent) = surface.get_parent_surface() else {
            return;
        };
        self.popup_placements.insert(
            surface.wl_surface().id(),
            PopupPlacement {
                parent: parent.id(),
                geometry,
            },
        );
    }
}

fn tiling_area() -> Rect {
    Rect {
        x: 0,
        y: 0,
        w: OUTPUT_W,
        h: OUTPUT_H,
    }
}

/// Modifier mask in `core::actions` terms.  Lock and num-lock state are not
/// part of the match, as on X11.
fn modifier_mask(mods: &ModifiersState) -> u16 {
    let mut mask = 0;
    if mods.shift {
        mask |= MOD_SHIFT;
    }
    if mods.ctrl {
        mask |= MOD_CONTROL;
    }
    if mods.alt {
        mask |= MOD_1;
    }
    if mods.logo {
        mask |= MOD_4;
    }
    mask
}

/// Current surface size from the committed buffer, in surface coordinates.
fn surface_size(surface: &WlSurface) -> Option<(i32, i32)> {
    smithay::backend::renderer::utils::with_renderer_surface_state(surface, |state| {
        state.surface_size().map(|size| (size.w, size.h))
    })
    .flatten()
}

/// Whether the surface currently has a non-null buffer attached.
fn surface_has_buffer(surface: &WlSurface) -> bool {
    smithay::backend::renderer::utils::with_renderer_surface_state(surface, |state| {
        state.buffer().is_some()
    })
    .unwrap_or(false)
}

// ─── Smithay handler traits ────────────────────────────────────────────────

impl smithay::wayland::compositor::CompositorHandler for RwmState {
    fn compositor_state(&mut self) -> &mut smithay::wayland::compositor::CompositorState {
        &mut self.compositor
    }

    fn client_compositor_state<'a>(
        &self,
        client: &'a Client,
    ) -> &'a smithay::wayland::compositor::CompositorClientState {
        &client.get_data::<RwmClientData>().unwrap().compositor_state
    }

    fn new_surface(&mut self, _surface: &WlSurface) {}

    fn commit(&mut self, surface: &WlSurface) {
        smithay::backend::renderer::utils::on_commit_buffer_handler::<RwmState>(surface);

        let valid_shm = smithay::backend::renderer::utils::with_renderer_surface_state(
            surface,
            |state| {
                let buffer = state.buffer()?;
                if state.surface_size().is_none() {
                    return None;
                }
                smithay::wayland::shm::with_buffer_contents(buffer, |_ptr, len, data| {
                    let row_bytes = (data.width as usize).saturating_mul(4);
                    data.width > 0
                        && data.height > 0
                        && data.stride as usize >= row_bytes
                        && data.offset >= 0
                        && (data.offset as usize)
                            + (data.height as usize).saturating_mul(data.stride as usize)
                            <= len
                })
                .ok()
            },
        )
        .flatten()
        .unwrap_or(false);

        let is_toplevel = self
            .xdg_shell
            .toplevel_surfaces()
            .iter()
            .any(|toplevel| toplevel.wl_surface() == surface);

        if valid_shm && is_toplevel {
            self.tracker.record(LifecycleEvent::ShmBufferAttached);
        }

        // Deferred keyboard focus: when the grabbed popup commits with a
        // buffer, transfer keyboard focus to it now.  This avoids giving
        // keyboard enter to an unmapped popup.
        if let Some(ref grab) = self.popup_grab {
            if surface.id() == grab.surface && surface_has_buffer(surface) {
                let target = self
                    .xdg_shell
                    .popup_surfaces()
                    .iter()
                    .find(|p| p.wl_surface().id() == grab.surface)
                    .map(|p| p.wl_surface().clone());
                if let Some(ref kb) = self.seat.get_keyboard() {
                    if kb.current_focus() != target {
                        kb.set_focus(self, target, SERIAL_COUNTER.next_serial());
                    }
                }
            }
        }

        self.sync_mapping(surface);
    }

    fn destroyed(&mut self, _surface: &WlSurface) {
        self.tracker.record(LifecycleEvent::SurfaceDestroyed);
    }
}

impl smithay::wayland::shm::ShmHandler for RwmState {
    fn shm_state(&self) -> &smithay::wayland::shm::ShmState {
        &self.shm
    }
}

impl smithay::wayland::buffer::BufferHandler for RwmState {
    fn buffer_destroyed(
        &mut self,
        _buffer: &smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer,
    ) {
    }
}

impl smithay::wayland::output::OutputHandler for RwmState {}

impl smithay::wayland::shell::xdg::XdgShellHandler for RwmState {
    fn xdg_shell_state(&mut self) -> &mut smithay::wayland::shell::xdg::XdgShellState {
        &mut self.xdg_shell
    }

    fn new_toplevel(&mut self, surface: smithay::wayland::shell::xdg::ToplevelSurface) {
        self.tracker.record(LifecycleEvent::ToplevelCreated);
        let leaf = self.next_leaf;
        self.next_leaf = self.next_leaf.wrapping_add(1);
        self.leaf_by_surface.insert(surface.wl_surface().id(), leaf);
        self.reflow();
    }

    fn parent_changed(&mut self, surface: smithay::wayland::shell::xdg::ToplevelSurface) {
        let wl = surface.wl_surface().clone();
        self.sync_mapping(&wl);
    }

    fn new_popup(
        &mut self,
        surface: smithay::wayland::shell::xdg::PopupSurface,
        positioner: smithay::wayland::shell::xdg::PositionerState,
    ) {
        self.tracker.record(LifecycleEvent::PopupCreated);
        let geometry = self.popup_geometry(&surface, &positioner);
        self.place_popup(&surface, geometry);
        surface.with_pending_state(|state| state.geometry = geometry);
        if surface.send_configure().is_ok() {
            self.tracker.record(LifecycleEvent::ConfigureSent);
        }
    }

    fn popup_destroyed(&mut self, surface: smithay::wayland::shell::xdg::PopupSurface) {
        self.tracker.record(LifecycleEvent::PopupDestroyed);
        self.popup_placements.remove(&surface.wl_surface().id());
        // Remove from the dismissed set so the counter is accurate.
        self.dismissed_popup_surfaces
            .remove(&surface.wl_surface().id());
        // Clear the grab if this popup was the grabbed one, restoring keyboard focus.
        // Clone the surface ID first so we can then mutably borrow.
        let grabbed = surface.wl_surface().id();
        if self.popup_grab.as_ref().map(|g| g.surface == grabbed).unwrap_or(false) {
            let grab = self.popup_grab.take().unwrap();
            self.restore_keyboard_focus(grab.saved_keyboard_focus);
        }
    }

    fn grab(
        &mut self,
        surface: smithay::wayland::shell::xdg::PopupSurface,
        seat: smithay::reexports::wayland_server::protocol::wl_seat::WlSeat,
        serial: smithay::utils::Serial,
    ) {
        let serial_u32 = u32::from(serial);

        // 1. Serial must be non-zero.  Per xdg-shell protocol, the serial must
        //    have come from a user event (button press, key press, touch).
        //    Serial 0 means the client didn't associate the grab with any
        //    user action — this is a protocol violation.
        if serial_u32 == 0 {
            surface.send_popup_done();
            self.tracker.record(LifecycleEvent::PopupDismissed);
            return;
        }

        // 2. The seat must be alive.  Seat objects are server-created globals;
        //    clients cannot forge seat objects — they come from the server.
        //    If the seat is dead, the grab is invalid.
        if !seat.is_alive() {
            surface.send_popup_done();
            self.tracker.record(LifecycleEvent::PopupDismissed);
            return;
        }

        // 3. Check the popup is NOT committed (mapped) yet.  Per xdg-shell
        //    spec, grab must happen before the popup is mapped.
        let committed = compositor::with_states(surface.wl_surface(), |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgPopupSurfaceData>()
                .unwrap()
                .lock()
                .unwrap()
                .committed
        });
        if committed {
            surface.send_popup_done();
            self.tracker.record(LifecycleEvent::PopupDismissed);
            return;
        }

        // 4. The parent surface must be alive.  If the parent was destroyed,
        //    the grab is invalid.  We use IsAlive trait on the parent WlSurface.
        let parent_alive = surface.get_parent_surface()
            .map(|p| p.is_alive())
            .unwrap_or(false);
        if !parent_alive {
            surface.send_popup_done();
            self.tracker.record(LifecycleEvent::PopupDismissed);
            return;
        }

        // 5. Validate client identity: the popup and its parent must both
        //    originate from the same Wayland client connection.  This
        //    prevents cross-client grab injection.  We use ObjectId::
        //    same_client_as() to verify the parent surface's ObjectId
        //    shares the same client as the popup surface's ObjectId.
        let popup_id = surface.wl_surface().id();
        let client_ok = surface.get_parent_surface()
            .map(|p| popup_id.same_client_as(&p.id()))
            .unwrap_or(true);
        if !client_ok {
            surface.send_popup_done();
            self.tracker.record(LifecycleEvent::PopupDismissed);
            return;
        }

        // 6. No other grab should exist.  Only the topmost popup can grab.
        if self.popup_grab.is_some() {
            surface.send_popup_done();
            self.tracker.record(LifecycleEvent::PopupDismissed);
            return;
        }

        // 7. Seat identity: verify the requesting seat is the server seat.
        //    This prevents cross-seat grab injection when multiple seats
        //    exist.  Smithay's Seat::owns() checks whether the WlSeat
        //    resource is associated with this Seat instance.
        if !self.seat.owns(&seat) {
            surface.send_popup_done();
            self.tracker.record(LifecycleEvent::PopupDismissed);
            return;
        }

        // 8. Active-seat provenance: verify the grab originated from a real
        //    button event on the server seat.  After a button press, Smithay
        //    installs an internal grab (ClickGrab) with that event's serial
        //    and current focus.  We use grab_start_data() to check:
        //    (a) an active grab exists (proving serial came from a real event),
        //    (b) the focus at grab start is from the same client as the
        //        popup, preventing cross-client grab injection.
        let popup_id = surface.wl_surface().id();
        if let Some(pointer) = self.seat.get_pointer() {
            let sd = pointer.grab_start_data();
            if let Some(start_data) = sd {
                // An active grab exists — the serial was issued by a real
                // button event on this seat.  Now check that the focus at
                // grab start matches the popup's client.
                // A press over no surface has no owning client, so the grab
                // cannot be shared with any popup, even one holding the serial.
                use smithay::wayland::seat::WaylandFocus;
                let focus_client_ok = start_data
                    .focus
                    .as_ref()
                    .and_then(|(focus, _)| focus.wl_surface())
                    .map(|s| popup_id.same_client_as(&s.id()))
                    .unwrap_or(false);
                if !focus_client_ok {
                    surface.send_popup_done();
                    self.tracker.record(LifecycleEvent::PopupDismissed);
                    return;
                }

                // 9. Exact serial match: verify the active grab's serial
                //    equals the requested serial.  grab_start_data() only
                //    proves SOME grab exists; has_grab(serial) proves the
                //    grab's serial matches exactly, preventing serial reuse.
                let has_it = pointer.has_grab(serial);
                if !has_it {
                    surface.send_popup_done();
                    self.tracker.record(LifecycleEvent::PopupDismissed);
                    return;
                }
            } else {
                // No active grab — the serial could not be proven to come
                // from a real button event on this seat.  Reject.
                surface.send_popup_done();
                self.tracker.record(LifecycleEvent::PopupDismissed);
                return;
            }
        }

        // All checks passed — accept the grab.  Save current keyboard focus.
        // Keyboard focus is NOT transferred here; the popup may not yet be
        // mapped (have a committed buffer).  The compositor commit handler
        // transfers focus when the grabbed popup first commits.
        let popup_wl = surface.wl_surface().clone();
        let mut saved_keyboard_focus: Option<WlSurface> = None;
        if let Some(kb) = self.seat.get_keyboard() {
            saved_keyboard_focus = kb.current_focus();
        }
        let surface_id = popup_wl.id();
        self.popup_grab = Some(PopupGrab {
            surface: surface_id,
            saved_keyboard_focus,
        });
    }

    fn reposition_request(
        &mut self,
        surface: smithay::wayland::shell::xdg::PopupSurface,
        positioner: smithay::wayland::shell::xdg::PositionerState,
        token: u32,
    ) {
        let geometry = self.popup_geometry(&surface, &positioner);
        surface.with_pending_state(|state| state.geometry = geometry);
        surface.send_repositioned(token);
        self.tracker.record(LifecycleEvent::ConfigureSent);
    }

    fn ack_configure(
        &mut self,
        _surface: WlSurface,
        _configure: smithay::wayland::shell::xdg::Configure,
    ) {
        self.tracker.record(LifecycleEvent::ConfigureAcked);
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        if let Some(&leaf) = self.leaf_by_surface.get(&surface.wl_surface().id()) {
            self.set_fullscreen(leaf, true);
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(&leaf) = self.leaf_by_surface.get(&surface.wl_surface().id()) {
            self.set_fullscreen(leaf, false);
        }
    }

    fn toplevel_destroyed(&mut self, surface: smithay::wayland::shell::xdg::ToplevelSurface) {
        self.tracker.record(LifecycleEvent::ToplevelDestroyed);
        let wl = surface.wl_surface().clone();
        // Send popup_done to child popups whose parent was destroyed, but only
        // for children that have NOT already received popup_done from a
        // dismissal.  Dismissed popups were tracked by dismiss_grab, and
        // their surface ObjectId is removed from the set when the popup is
        // destroyed (so destroyed-but-not-yet-dismissed popups still receive
        // popup_done here).
        let children: Vec<_> = self
            .xdg_shell
            .popup_surfaces()
            .iter()
            .filter(|popup| {
                popup.get_parent_surface().as_ref() == Some(&wl)
                    && !self.dismissed_popup_surfaces.contains(&popup.wl_surface().id())
            })
            .cloned()
            .collect();
        for popup in children {
            popup.send_popup_done();
            self.tracker.record(LifecycleEvent::PopupDismissed);
        }
        // Any grab on a popup under this parent is invalidated; dismiss the
        // grab (sends popup_done once) and restore keyboard focus.
        // Determine in two steps to avoid borrow conflicts.
        let need_dismiss = {
            let destroyed_parent_id = wl.id();
            self.popup_grab.as_ref().map_or(false, |grab| {
                self.xdg_shell
                    .popup_surfaces()
                    .iter()
                    .find(|p| p.wl_surface().id() == grab.surface)
                    .and_then(|p| p.get_parent_surface())
                    .map_or(false, |gp| gp.id() == destroyed_parent_id)
            })
        };
        if need_dismiss {
            let grab = self.popup_grab.take().unwrap();
            // popup_done was already sent in the children loop above;
            // just clear the grab state and restore keyboard focus.
            self.restore_keyboard_focus(grab.saved_keyboard_focus);
        }
        if let Some(leaf) = self.leaf_by_surface.remove(&wl.id()) {
            if self.fullscreen == Some(leaf) {
                self.fullscreen = None;
            }
            if self.workspace.unmap(leaf) {
                self.tracker.record(LifecycleEvent::SurfaceUnmapped);
            }
            self.reflow();
        }
    }
}

impl smithay::input::SeatHandler for RwmState {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(
        &mut self,
        _seat: &smithay::input::Seat<Self>,
        _focused: Option<&Self::KeyboardFocus>,
    ) {
    }

    fn cursor_image(
        &mut self,
        _seat: &smithay::input::Seat<Self>,
        _image: smithay::input::pointer::CursorImageStatus,
    ) {
    }

    fn led_state_changed(
        &mut self,
        _seat: &smithay::input::Seat<Self>,
        _led_state: smithay::input::keyboard::LedState,
    ) {
    }
}

smithay::delegate_compositor!(RwmState);
smithay::delegate_shm!(RwmState);
smithay::delegate_output!(RwmState);
smithay::delegate_seat!(RwmState);
smithay::delegate_xdg_shell!(RwmState);

// ─── Display wrapper ───────────────────────────────────────────────────────

static SOCKET_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn create_private_socket_dir() -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    let base = std::env::temp_dir();
    if !base.is_absolute() {
        return Err("Wayland socket temp directory is not absolute".into());
    }

    for _ in 0..64 {
        let unique = SOCKET_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("rwm-wl-{}-{unique}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(Box::new(err)),
        }
    }
    Err("could not create a unique private Wayland socket directory".into())
}

fn validate_display_name(display_name: Option<String>) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let name = display_name.unwrap_or_else(|| format!("rwm-wayland-{}", std::process::id()));
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\0')
    {
        return Err(format!("invalid Wayland socket name '{name}'").into());
    }
    Ok(name)
}

fn check_socket_path_len(path: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Linux sockaddr_un.sun_path is 108 bytes including the trailing NUL.
    if path.as_os_str().as_bytes().len() >= 108 {
        return Err(format!("Wayland socket path is too long: {}", path.display()).into());
    }
    Ok(())
}

/// Smithay Wayland compositor display.
///
/// Owns the anonymous `Display<RwmState>` (protocol state machine), a
/// `ListeningSocket` bound to a private temp directory, and the `RwmState`.
/// No `WAYLAND_DISPLAY` or `XDG_RUNTIME_DIR` environment variable is mutated.
pub struct WaylandDisplay {
    /// Smithay display — owns client list, globals.
    display: Display<RwmState>,
    /// Listening socket — `None` only if constructed without one.
    socket: Option<ListeningSocket>,
    /// Private socket directory (removed on drop).
    socket_dir: Option<PathBuf>,
    /// Full socket path on disk.
    socket_path: Option<PathBuf>,
    /// Compositor state — passed to `dispatch_clients`.
    state: RwmState,
    /// Shared lifecycle tracker (also held by each `RwmClientData`).
    tracker: Arc<LifecycleTracker>,
    /// First fatal error recorded from a calloop callback.  Later errors are
    /// dropped: once the loop is failing, the first cause is what matters.
    fatal: Option<String>,
    /// Number of accepted connections (diagnostics).
    accepted_clients: usize,
    /// Shutdown requested flag shared with `WaylandPlatform`.
    shutdown: Arc<AtomicBool>,
}

impl WaylandDisplay {
    /// Create a new Wayland display, binding a listening socket inside a
    /// private `0700` directory under the temp directory.
    pub fn new(
        display_name: Option<String>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let name = validate_display_name(display_name)?;
        let dir = create_private_socket_dir()?;
        let socket_path = dir.join(&name);
        if let Err(err) = check_socket_path_len(&socket_path) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(err);
        }

        let result = (|| -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
            let socket = ListeningSocket::bind_absolute(socket_path.clone())?;
            let display = Display::<RwmState>::new()?;
            let dh = display.handle();
            let tracker = Arc::new(LifecycleTracker::new());
            let state = RwmState::new_with_globals(&dh, tracker.clone())?;
            Ok(Self {
                display,
                socket: Some(socket),
                socket_dir: Some(dir.clone()),
                socket_path: Some(socket_path),
                state,
                tracker,
                fatal: None,
                accepted_clients: 0,
                shutdown: Arc::new(AtomicBool::new(false)),
            })
        })();

        if result.is_err() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        result
    }

    /// Accept one pending connection and insert it into the display.
    pub fn accept_client(&mut self) -> io::Result<bool> {
        let Some(socket) = self.socket.as_ref() else {
            return Ok(false);
        };
        let Some(stream) = socket.accept()? else {
            return Ok(false);
        };
        let data = Arc::new(RwmClientData::new(self.tracker.clone()));
        let _client = self.display.handle().insert_client(stream, data)?;
        self.accepted_clients += 1;
        Ok(true)
    }

    /// Accept all pending connections, returning how many were inserted.
    pub fn accept_all_clients(&mut self) -> io::Result<usize> {
        let mut accepted = 0;
        while self.accept_client()? {
            accepted += 1;
        }
        Ok(accepted)
    }

    /// Full socket path on disk.
    pub fn socket_path(&self) -> Option<&Path> {
        self.socket_path.as_deref()
    }

    /// Private socket directory.
    pub fn socket_dir(&self) -> Option<&Path> {
        self.socket_dir.as_deref()
    }

    /// Socket filename (e.g. "rwm-wayland-12345").
    pub fn socket_name(&self) -> &str {
        self.socket_path
            .as_ref()
            .and_then(|p| p.file_name().and_then(OsStr::to_str))
            .unwrap_or("")
    }

    /// Borrow the listening socket (for calloop source creation).
    pub fn listening_socket(&self) -> Option<&ListeningSocket> {
        self.socket.as_ref()
    }

    /// Get the display handle.
    pub fn dh(&self) -> DisplayHandle {
        self.display.handle()
    }

    /// Lifecycle snapshot for diagnostics and tests.
    pub fn lifecycle(&self) -> LifecycleSnapshot {
        self.tracker.snapshot()
    }

    /// Shared lifecycle tracker.
    pub fn tracker(&self) -> Arc<LifecycleTracker> {
        self.tracker.clone()
    }

    /// Number of accepted connections since creation.
    pub fn accepted_clients(&self) -> usize {
        self.accepted_clients
    }

    /// Borrow compositor state.
    pub fn state(&self) -> &RwmState {
        &self.state
    }

    /// Request a clean shutdown of the production loop.
    pub fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }

    /// Whether shutdown has been requested.
    pub fn is_shutdown_requested(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }

    /// Apply one seat input event on the loop thread, then flush the
    /// resulting enter/leave, key, pointer and configure events.
    pub fn apply_input(&mut self, input: SeatInput) {
        match input {
            SeatInput::Key { keycode, pressed, time } => self.state.key_input(keycode, pressed, time),
            SeatInput::PointerMotion { x, y, time } => self.state.pointer_motion(x, y, time),
            SeatInput::PointerButton { button, pressed, time } => {
                self.state.pointer_button(button, pressed, time)
            }
            SeatInput::PointerAxis {
                source,
                vertical,
                horizontal,
                v120,
                stop_vertical,
                stop_horizontal,
                time,
            } => {
                self.state.pointer_axis(
                    if source == SmithayAxisSource::Finger as u32 {
                        SmithayAxisSource::Finger
                    } else if source == SmithayAxisSource::Wheel as u32 {
                        SmithayAxisSource::Wheel
                    } else {
                        SmithayAxisSource::Continuous
                    },
                    vertical,
                    horizontal,
                    v120,
                    stop_vertical,
                    stop_horizontal,
                    time,
                )
            }
        }
        if let Err(err) = self.display.flush_clients() {
            self.record_error("flush input", err);
        }
    }

    /// Flush pending events to clients.
    pub fn flush(&mut self) -> io::Result<()> {
        self.display.flush_clients()
    }

    /// Inject a key event given an XKB keycode (evdev + 8).
    pub fn key_input(&mut self, code: u32, pressed: bool, time: u32) {
        self.apply_input(SeatInput::Key { keycode: Keycode::new(code), pressed, time });
    }

    /// Inject a key event given a raw Linux evdev code.
    pub fn evdev_key_input(&mut self, code: u32, pressed: bool, time: u32) {
        self.apply_input(evdev_key_event(code, pressed, time));
    }

    /// Convenience wrapper: inject pointer motion.
    pub fn pointer_motion(&mut self, x: f64, y: f64, time: u32) {
        self.apply_input(SeatInput::PointerMotion { x, y, time });
    }

    /// Convenience wrapper: inject a pointer button event.
    pub fn pointer_button(&mut self, button: u32, pressed: bool, time: u32) {
        self.apply_input(SeatInput::PointerButton { button, pressed, time });
    }

    /// Convenience wrapper: inject a pointer axis/scroll event.
    pub fn pointer_axis(
        &mut self,
        source: SmithayAxisSource,
        vertical: f64,
        horizontal: f64,
        v120: Option<(i32, i32)>,
        stop_vertical: bool,
        stop_horizontal: bool,
        time: u32,
    ) {
        self.apply_input(SeatInput::PointerAxis {
            source: source as u32,
            vertical,
            horizontal,
            v120,
            stop_vertical,
            stop_horizontal,
            time,
        });
    }

    /// Dispatch pending client requests and flush queued events.
    pub fn dispatch(&mut self) -> io::Result<usize> {
        let count = self.display.dispatch_clients(&mut self.state)?;
        self.display.flush_clients()?;
        Ok(count)
    }

    /// Flush pending wire events to all connected clients.
    pub fn flush_clients(&mut self) {
        let _ = self.display.flush_clients();
    }

    pub(crate) fn dispatch_clients(&mut self) -> io::Result<usize> {
        self.display.dispatch_clients(&mut self.state)
    }

    /// Record an error from a loop callback.  Transient conditions (would
    /// block, interrupted, aborted accept) are retried on the next readiness
    /// event and are not recorded.  Anything else is fatal and is kept only
    /// if no earlier fatal error exists.
    pub(crate) fn record_error(&mut self, context: &str, err: io::Error) {
        if is_transient(&err) {
            return;
        }
        if self.fatal.is_none() {
            self.fatal = Some(format!("{context}: {err}"));
        }
    }

    pub(crate) fn fatal_error(&self) -> Option<&str> {
        self.fatal.as_deref()
    }

    pub(crate) fn take_fatal_error(&mut self) -> Option<String> {
        self.fatal.take()
    }

    /// Create a calloop event source for the listening socket.
    pub fn create_listen_source(
        &self,
    ) -> io::Result<Option<crate::platform::wayland::event::WaylandListenSource>> {
        let Some(socket) = self.socket.as_ref() else {
            return Ok(None);
        };
        crate::platform::wayland::event::WaylandListenSource::new(socket).map(Some)
    }

    /// Create a calloop event source for the display (client poll fd).
    pub fn create_dispatch_source(
        &self,
    ) -> io::Result<crate::platform::wayland::event::WaylandEventSource> {
        crate::platform::wayland::event::WaylandEventSource::new(&self.display)
    }
}

fn is_transient(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted
    )
}

impl Drop for WaylandDisplay {
    fn drop(&mut self) {
        // Close the listening socket first so its Drop removes socket + lock files.
        let _ = self.socket.take();
        if let Some(dir) = self.socket_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[cfg(test)]
mod key_unit_tests {
    use super::*;

    #[test]
    fn evdev_codes_convert_once_to_xkb() {
        assert_eq!(
            evdev_key_event(15, true, 1),
            SeatInput::Key { keycode: Keycode::new(23), pressed: true, time: 1 }
        );
        assert_eq!(
            evdev_key_event(56, false, 2),
            SeatInput::Key { keycode: Keycode::new(64), pressed: false, time: 2 }
        );
    }

    #[test]
    fn evdev_path_matches_xkb_callers_used_by_wire_tests() {
        for (evdev, xkb) in [(15, 23), (100, 108), (42, 50)] {
            assert_eq!(
                evdev_key_event(evdev, true, 0),
                SeatInput::Key { keycode: Keycode::new(xkb), pressed: true, time: 0 },
                "evdev {evdev} should map to XKB {xkb}"
            );
        }
    }
}
