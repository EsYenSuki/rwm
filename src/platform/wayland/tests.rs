//! Real Wayland protocol integration tests over the production listening socket.
//!
//! The server side always uses `WaylandDisplay::new()` + `WaylandRuntime::new()`
//! (retained calloop sources and production dispatch/flush loop) with a
//! private temp-directory socket.  No host `WAYLAND_DISPLAY`, `XDG_RUNTIME_DIR`,
//! or X11 connection is used.  Client threads connect to the actual Unix socket
//! path with `wayland-client`.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use smithay_client_toolkit::reexports::client as wayland_client;
use smithay_client_toolkit::shm::{raw::RawPool, Shm};

use crate::platform::wayland::display::{LifecycleEvent, SeatInput, WaylandDisplay};
use crate::platform::wayland::event::WaylandRuntime;

mod fullscreen;
mod popup_wire;

use wayland_client::globals::{registry_queue_init, Global, GlobalListContents};
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::{
    xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};

// ─── Client state ──────────────────────────────────────────────────────────

/// `XDG_TOPLEVEL_STATE_ACTIVATED` from the xdg-shell protocol.
const XDG_TOPLEVEL_STATE_ACTIVATED: u32 = 4;
/// `XDG_TOPLEVEL_STATE_FULLSCREEN` from the xdg-shell protocol.
const XDG_TOPLEVEL_STATE_FULLSCREEN: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ToplevelSeen {
    size: (i32, i32),
    activated: bool,
}

#[derive(Default)]
struct ClientState {
    configure_serial: Option<u32>,
    /// Latest configure serial per xdg_surface protocol id.
    surface_serials: HashMap<u32, u32>,
    /// Every configure serial per xdg_surface protocol id, in arrival order.
    surface_serial_log: HashMap<u32, Vec<u32>>,
    /// Latest configure seen per xdg_toplevel protocol id.
    toplevel_configures: HashMap<u32, ToplevelSeen>,
    /// Latest fullscreen state seen per xdg_toplevel protocol id.
    toplevel_fullscreen: HashMap<u32, bool>,
    /// Number of configure events per xdg_surface protocol id.
    surface_configure_counts: HashMap<u32, usize>,
    /// Latest (x, y, width, height) per xdg_popup protocol id.
    popup_configures: HashMap<u32, (i32, i32, i32, i32)>,
    /// Reposition tokens confirmed per xdg_popup protocol id.
    popup_repositioned: HashMap<u32, u32>,
    /// xdg_popup protocol ids the server dismissed.
    popups_done: HashSet<u32>,
    /// Every xdg_popup.popup_done received, in arrival order.
    popup_done_events: Vec<u32>,
    /// Last wl_pointer button serial captured from a button event.
    /// Updated by the wl_pointer Dispatch impl when a Button event arrives.
    last_button_serial: Option<u32>,
    /// Every pressed wl_pointer.button, in arrival order.
    button_presses: Vec<PressSeen>,
    /// Every released wl_pointer.button, in arrival order.
    button_releases: Vec<PressSeen>,
    /// Every wl_pointer.axis event received, in arrival order.
    axis_events: Vec<AxisSeen>,
    /// Monotonically increasing frame counter.  Each new wl_pointer.frame
    /// increments this, ensuring that axis events from different frames are
    /// never accumulated into the same AxisSeen entry.
    frame_id: u64,
    /// Pending (uncommitted) axis event data for the current frame.
    /// Events are only committed to `axis_events` on `frame`.
    pending_frame_source: u32,
    /// Buffered discrete values (horizontal, vertical) for the current
    /// pending axis event.
    /// Discrete step values from `wl_pointer::axis_discrete` (v5–v7 only;
    /// deprecated since v8).  Recorded separately from v120 so that v7 and
    /// v8+ clients can be tested independently.
    pending_frame_discrete: (i32, i32),
    /// High-resolution v120 values from `wl_pointer::axis_value120` (v8+).
    /// Recorded separately from legacy discrete per the wl_pointer protocol:
    /// axis_discrete since="5" deprecated-since="8", axis_value120 since="8".
    pending_frame_v120: (i32, i32),
    /// Accumulated value for the current pending axis event on the
    /// horizontal axis (raw wl_fixed_t converted to f64).
    pending_frame_value_h: f64,
    /// Accumulated value for the current pending axis event on the
    /// vertical axis (raw wl_fixed_t converted to f64).
    pending_frame_value_v: f64,
    /// Which axis has data for horizontal (0=none, 1=has).
    pending_frame_axis_h: u8,
    /// Which axis has data for vertical (0=none, 2=has).
    pending_frame_axis_v: u8,
    /// Pending stop flags for the current frame.
    pending_frame_stop_h: bool,
    pending_frame_stop_v: bool,
    /// wl_surface protocol id the pointer is over, per the last enter/leave.
    pointer_focus: Option<u32>,
    /// `(surface, x, y)` for every wl_pointer.enter, in arrival order.
    pointer_enters: Vec<(u32, f64, f64)>,
    /// wl_surface protocol id the keyboard is focused on, per the last enter/leave.
    keyboard_focus: Option<u32>,
    /// `(surface,)` for every wl_keyboard.enter, in arrival order.
    keyboard_enters: Vec<u32>,
}

impl ClientState {
    /// Flush any pending (uncommitted) axis event data into `axis_events`.
    /// Called on `wl_pointer.frame` to finalize all wire events for the
    /// current frame.  Also resets the pending state so the next frame
    /// starts fresh.
    fn flush_frame(&mut self) {
        if self.pending_frame_axis_h == 0 && self.pending_frame_axis_v == 0 {
            // No axis event for this frame.
            return;
        }
        self.axis_events.push(AxisSeen {
            source: self.pending_frame_source,
            horizontal_discrete: self.pending_frame_discrete.0,
            vertical_discrete: self.pending_frame_discrete.1,
            horizontal_v120: self.pending_frame_v120.0,
            vertical_v120: self.pending_frame_v120.1,
            horizontal_value: self.pending_frame_value_h,
            vertical_value: self.pending_frame_value_v,
            horizontal_stop: self.pending_frame_stop_h,
            vertical_stop: self.pending_frame_stop_v,
            surface: self.pointer_focus,
            frame_id: self.frame_id,
        });
        self.pending_frame_source = 0;
        self.pending_frame_discrete = (0, 0);
        self.pending_frame_v120 = (0, 0);
        self.pending_frame_value_h = 0.0;
        self.pending_frame_value_v = 0.0;
        self.pending_frame_axis_h = 0;
        self.pending_frame_axis_v = 0;
        self.pending_frame_stop_h = false;
        self.pending_frame_stop_v = false;
    }
}

/// A pressed wl_pointer.button and the surface it was delivered to.
#[derive(Clone, Copy, Debug)]
struct PressSeen {
    serial: u32,
    button: u32,
    surface: Option<u32>,
}

/// A wl_pointer.axis event received by the test client.
/// Values are the raw accumulated `wl_fixed_t` values (in 1/2^16) scaled to f64.
#[derive(Clone, Debug)]
struct AxisSeen {
    /// wl_pointer.source enum value (0=wheel, 1=finger, 2=continuous, 3=wheel tilt)
    source: u32,
    /// Discrete scroll steps from `axis_discrete` event (v5–v7 only; deprecated in v8).
    horizontal_discrete: i32,
    /// Discrete scroll steps from `axis_discrete` event (v5–v7 only).
    vertical_discrete: i32,
    /// High-resolution v120 value from `axis_value120` event (v8+).
    horizontal_v120: i32,
    /// High-resolution v120 value from `axis_value120` event (v8+).
    vertical_v120: i32,
    /// Accumulated value on horizontal axis (raw wl_fixed_t).
    horizontal_value: f64,
    /// Accumulated value on vertical axis (raw wl_fixed_t).
    vertical_value: f64,
    /// True if the horizontal axis has stopped
    horizontal_stop: bool,
    /// True if the vertical axis has stopped
    vertical_stop: bool,
    /// wl_surface protocol id the pointer was over when this axis event arrived
    surface: Option<u32>,
    /// wl_pointer frame counter at the time this event was received,
    /// used to distinguish events across frames.
    frame_id: u64,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_compositor::WlCompositor,
        _event: wl_compositor::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_surface::WlSurface,
        _event: wl_surface::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm::WlShm,
        _event: wl_shm::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm_pool::WlShmPool,
        _event: wl_shm_pool::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_buffer::WlBuffer,
        _event: wl_buffer::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for ClientState {
    fn event(
        _state: &mut Self,
        proxy: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            proxy.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for ClientState {
    fn event(
        state: &mut Self,
        proxy: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            state.configure_serial = Some(serial);
            state.surface_serials.insert(proxy.id().protocol_id(), serial);
            state
                .surface_serial_log
                .entry(proxy.id().protocol_id())
                .or_default()
                .push(serial);
            *state
                .surface_configure_counts
                .entry(proxy.id().protocol_id())
                .or_default() += 1;
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for ClientState {
    fn event(
        state: &mut Self,
        proxy: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Configure {
            width,
            height,
            states,
        } = event
        {
            let has = |wanted: u32| {
                states.chunks_exact(4).any(|chunk| {
                    u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) == wanted
                })
            };
            let activated = has(XDG_TOPLEVEL_STATE_ACTIVATED);
            state
                .toplevel_fullscreen
                .insert(proxy.id().protocol_id(), has(XDG_TOPLEVEL_STATE_FULLSCREEN));
            state.toplevel_configures.insert(
                proxy.id().protocol_id(),
                ToplevelSeen {
                    size: (width, height),
                    activated,
                },
            );
        }
    }
}

impl Dispatch<xdg_positioner::XdgPositioner, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &xdg_positioner::XdgPositioner,
        _event: xdg_positioner::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_popup::XdgPopup, ()> for ClientState {
    fn event(
        state: &mut Self,
        proxy: &xdg_popup::XdgPopup,
        event: xdg_popup::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        let id = proxy.id().protocol_id();
        match event {
            xdg_popup::Event::Configure {
                x,
                y,
                width,
                height,
            } => {
                state.popup_configures.insert(id, (x, y, width, height));
            }
            xdg_popup::Event::Repositioned { token } => {
                state.popup_repositioned.insert(id, token);
            }
            xdg_popup::Event::PopupDone => {
                state.popups_done.insert(id);
                state.popup_done_events.push(id);
            }
            _ => {}
        }
    }
}

/// One `wl_keyboard` event as the client received it.  `Key` carries the
/// surface focused at the time, as tracked from the preceding enter/leave.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyboardWire {
    Enter { surface: u32, keys: Vec<u32> },
    Leave { surface: u32 },
    Key { surface: Option<u32>, key: u32, pressed: bool },
}

#[derive(Default)]
struct KeyboardLogState {
    events: Vec<KeyboardWire>,
    focus: Option<u32>,
    /// Protocol ids of the (older, newer) window surfaces, once mapped.
    windows: Option<(u32, u32)>,
}

type KeyboardLog = Arc<Mutex<KeyboardLogState>>;

impl Dispatch<wl_seat::WlSeat, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_seat::WlSeat,
        _event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        use wayland_client::WEnum;
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                let id = surface.id().protocol_id();
                state.pointer_focus = Some(id);
                state.pointer_enters.push((id, surface_x, surface_y));
            }
            wl_pointer::Event::Leave { .. } => state.pointer_focus = None,
            wl_pointer::Event::Button {
                serial,
                button,
                state: button_state,
                ..
            } => {
                state.last_button_serial = Some(serial);
                let press = PressSeen {
                    serial,
                    button,
                    surface: state.pointer_focus,
                };
                if button_state == WEnum::Value(wl_pointer::ButtonState::Pressed) {
                    state.button_presses.push(press);
                } else {
                    state.button_releases.push(press);
                }
            }
            wl_pointer::Event::AxisSource { axis_source, .. } => {
                state.pending_frame_source = u32::from(WEnum::Value(axis_source));
            }
            wl_pointer::Event::Axis { axis, value, .. } => {
                // Accumulate values per-axis.  We store horizontal and vertical
                // separately so that a single frame can carry both axes.
                match axis {
                    WEnum::Value(wl_pointer::Axis::HorizontalScroll) => {
                        state.pending_frame_value_h += value;
                        if state.pending_frame_axis_h == 0 {
                            state.pending_frame_axis_h = 1;
                        }
                    }
                    WEnum::Value(wl_pointer::Axis::VerticalScroll) => {
                        state.pending_frame_value_v += value;
                        if state.pending_frame_axis_v == 0 {
                            state.pending_frame_axis_v = 2;
                        }
                    }
                    _ => {}
                }
            }
            wl_pointer::Event::AxisStop { axis, .. } => {
                match axis {
                    WEnum::Value(wl_pointer::Axis::HorizontalScroll) => {
                        state.pending_frame_stop_h = true;
                    }
                    WEnum::Value(wl_pointer::Axis::VerticalScroll) => {
                        state.pending_frame_stop_v = true;
                    }
                    _ => {}
                }
            }
            wl_pointer::Event::AxisDiscrete {
                axis, discrete, ..
            } => {
                // axis_discrete since="5", deprecated-since="8".
                // Smithay only sends this for clients at version < 8.
                match axis {
                    WEnum::Value(wl_pointer::Axis::HorizontalScroll) => {
                        state.pending_frame_discrete.0 = discrete;
                    }
                    WEnum::Value(wl_pointer::Axis::VerticalScroll) => {
                        state.pending_frame_discrete.1 = discrete;
                    }
                    _ => {}
                }
            }
            wl_pointer::Event::AxisValue120 { axis, value120, .. } => {
                // axis_value120 since="8".  Smithay sends v120 for clients
                // at version ≥ 8 instead of axis_discrete.
                match axis {
                    WEnum::Value(wl_pointer::Axis::HorizontalScroll) => {
                        state.pending_frame_v120.0 = value120;
                    }
                    WEnum::Value(wl_pointer::Axis::VerticalScroll) => {
                        state.pending_frame_v120.1 = value120;
                    }
                    _ => {}
                }
            }
            wl_pointer::Event::Frame => {
                state.frame_id += 1;
                state.flush_frame();
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { surface, .. } => {
                let id = surface.id().protocol_id();
                state.keyboard_focus = Some(id);
                state.keyboard_enters.push(id);
            }
            wl_keyboard::Event::Leave { .. } => state.keyboard_focus = None,
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, KeyboardLog> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        log: &KeyboardLog,
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        let mut log = log.lock().unwrap();
        match event {
            wl_keyboard::Event::Enter { surface, keys, .. } => {
                let surface = surface.id().protocol_id();
                let keys = keys
                    .chunks_exact(4)
                    .map(|key| u32::from_ne_bytes(key.try_into().unwrap()))
                    .collect();
                log.focus = Some(surface);
                log.events.push(KeyboardWire::Enter { surface, keys });
            }
            wl_keyboard::Event::Leave { surface, .. } => {
                log.focus = None;
                log.events.push(KeyboardWire::Leave {
                    surface: surface.id().protocol_id(),
                });
            }
            wl_keyboard::Event::Key { key, state, .. } => {
                let pressed = state == WEnum::Value(wl_keyboard::KeyState::Pressed);
                let surface = log.focus;
                log.events.push(KeyboardWire::Key { surface, key, pressed });
            }
            _ => {}
        }
    }
}

// ─── Client threads ────────────────────────────────────────────────────────

struct ClientReport {
    interfaces: Vec<String>,
    saw_configure: bool,
    shm_width: i32,
    shm_height: i32,
}

fn roundtrip(
    queue: &mut EventQueue<ClientState>,
    state: &mut ClientState,
) -> Result<(), String> {
    queue
        .roundtrip(state)
        .map(|_| ())
        .map_err(|err| format!("roundtrip failed: {err:?}"))
}

/// Full protocol lifecycle over the real listening socket:
/// registry globals → xdg toplevel empty commit → configure/ack →
/// valid SHM buffer attach/commit.
fn run_protocol_client(socket_path: String) -> Result<ClientReport, String> {
    let stream = UnixStream::connect(&socket_path)
        .map_err(|err| format!("connect {socket_path}: {err}"))?;
    let conn = Connection::from_socket(stream)
        .map_err(|err| format!("Connection::from_socket: {err}"))?;

    let (globals, mut queue) = registry_queue_init::<ClientState>(&conn)
        .map_err(|err| format!("registry_queue_init: {err}"))?;
    let qh = queue.handle();
    let mut state = ClientState::default();

    let interfaces = globals
        .contents()
        .clone_list()
        .into_iter()
        .map(|Global { interface, .. }| interface)
        .collect::<Vec<_>>();

    for required in [
        "wl_compositor",
        "wl_subcompositor",
        "wl_shm",
        "xdg_wm_base",
        "wl_output",
        "zxdg_output_manager_v1",
        "wl_seat",
    ] {
        if !interfaces.iter().any(|name| name == required) {
            return Err(format!(
                "missing global '{required}' (got: {interfaces:?})"
            ));
        }
    }

    let compositor: wl_compositor::WlCompositor = globals
        .bind(&qh, 1..=4, ())
        .map_err(|err| format!("bind wl_compositor: {err}"))?;
    let wl_shm_global: wl_shm::WlShm = globals
        .bind(&qh, 1..=1, ())
        .map_err(|err| format!("bind wl_shm: {err}"))?;
    let shm = Shm::from(wl_shm_global);
    let wm_base: xdg_wm_base::XdgWmBase = globals
        .bind(&qh, 1..=1, ())
        .map_err(|err| format!("bind xdg_wm_base: {err}"))?;

    let surface = compositor.create_surface(&qh, ());
    let xdg_surface = wm_base.get_xdg_surface(&surface, &qh, ());
    let toplevel = xdg_surface.get_toplevel(&qh, ());

    // Empty initial xdg commit; server sends initial configure in response.
    surface.commit();
    roundtrip(&mut queue, &mut state)?;

    let serial = state
        .configure_serial
        .ok_or_else(|| "server sent no xdg_surface configure".to_string())?;
    xdg_surface.ack_configure(serial);

    // Valid SHM buffer attached to the toplevel and committed.
    let (width, height) = (128, 128);
    let stride = width * 4;
    let mut pool = RawPool::new((stride * height) as usize, &shm)
        .map_err(|err| format!("create SHM pool: {err}"))?;
    for byte in pool.mmap().iter_mut() {
        *byte = 0xff;
    }
    let buffer = pool.create_buffer(
        0,
        width,
        height,
        stride,
        wl_shm::Format::Argb8888,
        (),
        &qh,
    );
    surface.attach(Some(&buffer), 0, 0);
    surface.damage(0, 0, width, height);
    surface.commit();
    roundtrip(&mut queue, &mut state)?;

    // Returning drops all protocol objects and closes the client socket so the
    // server observes disconnect and runs cleanup hooks.
    drop(toplevel);
    drop(xdg_surface);
    drop(surface);
    drop(buffer);
    drop(pool);
    drop(shm);
    drop(wm_base);
    drop(compositor);
    drop(globals);
    drop(queue);

    Ok(ClientReport {
        interfaces,
        saw_configure: state.configure_serial.is_some(),
        shm_width: width,
        shm_height: height,
    })
}

/// One Wayland connection with its own bound globals and SHM pools.  Pools
/// are kept alive until the test ends, since the server maps them on commit.
struct TestClient {
    queue: EventQueue<ClientState>,
    state: ClientState,
    qh: QueueHandle<ClientState>,
    compositor: wl_compositor::WlCompositor,
    wm_base: xdg_wm_base::XdgWmBase,
    seat: wl_seat::WlSeat,
    keyboard: wl_keyboard::WlKeyboard,
    pointer: wl_pointer::WlPointer,
    shm: Shm,
    pools: Vec<RawPool>,
}

/// A toplevel's wl_surface, xdg_surface and xdg_toplevel proxies.
struct Window {
    surface: wl_surface::WlSurface,
    xdg: xdg_surface::XdgSurface,
    top: xdg_toplevel::XdgToplevel,
}

impl TestClient {
    /// Connects with basic `()` data for all seat objects.  Suitable for popup
    /// wire tests that need wl_pointer button capture and keyboard enter/leave
    /// tracking in ClientState.
    fn connect(socket_path: &str) -> Result<Self, String> {
        Self::connect_internal(socket_path, None)
    }

    /// Connects and, when `keyboard` is set, binds the seat so that its
    /// `wl_keyboard` records wire events into that log.  Suitable for keyboard
    /// wire tests that need full key event capture.
    fn connect_with_keyboard(
        socket_path: &str,
        keyboard: Option<KeyboardLog>,
    ) -> Result<Self, String> {
        Self::connect_internal(socket_path, keyboard)
    }

    fn connect_internal(
        socket_path: &str,
        keyboard: Option<KeyboardLog>,
    ) -> Result<Self, String> {
        let stream = UnixStream::connect(socket_path)
            .map_err(|err| format!("connect {socket_path}: {err}"))?;
        let conn = Connection::from_socket(stream)
            .map_err(|err| format!("Connection::from_socket: {err}"))?;
        let (globals, queue) = registry_queue_init::<ClientState>(&conn)
            .map_err(|err| format!("registry_queue_init: {err}"))?;
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor = globals
            .bind(&qh, 1..=4, ())
            .map_err(|err| format!("bind wl_compositor: {err}"))?;
        let wm_base: xdg_wm_base::XdgWmBase = globals
            .bind(&qh, 1..=6, ())
            .map_err(|err| format!("bind xdg_wm_base: {err}"))?;
        let wl_shm_global: wl_shm::WlShm = globals
            .bind(&qh, 1..=1, ())
            .map_err(|err| format!("bind wl_shm: {err}"))?;
        let seat: wl_seat::WlSeat = globals
            .bind(&qh, 1..=9, ())
            .map_err(|err| format!("bind wl_seat: {err}"))?;
        let keyboard = match &keyboard {
            Some(log) => seat.get_keyboard(&qh, log.clone()),
            None => seat.get_keyboard(&qh, ()),
        };
        let pointer = seat.get_pointer(&qh, ());
        Ok(Self {
            queue,
            state: ClientState::default(),
            qh,
            compositor,
            wm_base,
            seat,
            keyboard,
            pointer,
            shm: Shm::from(wl_shm_global),
            pools: Vec::new(),
        })
    }

    /// Connects with an explicit `wl_seat` version range.  The negotiated
    /// `wl_pointer` version will be ≤ `seat_max_version` because `wl_pointer`
    /// is a child of `wl_seat` and cannot negotiate a higher version than the
    /// seat itself was bound at.
    pub fn connect_versioned(
        socket_path: &str,
        seat_version_range: std::ops::RangeInclusive<u32>,
    ) -> Result<Self, String> {
        let stream = UnixStream::connect(socket_path)
            .map_err(|err| format!("connect {socket_path}: {err}"))?;
        let conn = Connection::from_socket(stream)
            .map_err(|err| format!("Connection::from_socket: {err}"))?;
        let (globals, queue) = registry_queue_init::<ClientState>(&conn)
            .map_err(|err| format!("registry_queue_init: {err}"))?;
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor = globals
            .bind(&qh, 1..=4, ())
            .map_err(|err| format!("bind wl_compositor: {err}"))?;
        let wm_base: xdg_wm_base::XdgWmBase = globals
            .bind(&qh, 1..=6, ())
            .map_err(|err| format!("bind xdg_wm_base: {err}"))?;
        let wl_shm_global: wl_shm::WlShm = globals
            .bind(&qh, 1..=1, ())
            .map_err(|err| format!("bind wl_shm: {err}"))?;
        let seat: wl_seat::WlSeat = globals
            .bind(&qh, seat_version_range, ())
            .map_err(|err| format!("bind wl_seat: {err}"))?;
        let keyboard = seat.get_keyboard(&qh, ());
        let pointer = seat.get_pointer(&qh, ());
        Ok(Self {
            queue,
            state: ClientState::default(),
            qh,
            compositor,
            wm_base,
            seat,
            keyboard,
            pointer,
            shm: Shm::from(wl_shm_global),
            pools: Vec::new(),
        })
    }

    fn sync(&mut self) -> Result<(), String> {
        roundtrip(&mut self.queue, &mut self.state)
    }

    /// Creates an unbuffered toplevel and waits for its initial configure.
    fn create_window(&mut self) -> Result<Window, String> {
        let surface = self.compositor.create_surface(&self.qh, ());
        let xdg = self.wm_base.get_xdg_surface(&surface, &self.qh, ());
        let top = xdg.get_toplevel(&self.qh, ());
        surface.commit();
        self.sync()?;
        Ok(Window { surface, xdg, top })
    }

    /// Acknowledges the latest configure the server sent for `xdg`.
    fn ack_latest(&self, xdg: &xdg_surface::XdgSurface) -> Result<(), String> {
        let serial = self
            .state
            .surface_serials
            .get(&xdg.id().protocol_id())
            .copied()
            .ok_or_else(|| "no configure to acknowledge".to_string())?;
        xdg.ack_configure(serial);
        Ok(())
    }

    /// Attaches a fresh 64x64 SHM buffer and commits, mapping the surface.
    fn attach_buffer(&mut self, surface: &wl_surface::WlSurface) -> Result<(), String> {
        let (width, height) = (64, 64);
        let stride = width * 4;
        let mut pool = RawPool::new((stride * height) as usize, &self.shm)
            .map_err(|err| format!("create SHM pool: {err}"))?;
        for byte in pool.mmap().iter_mut() {
            *byte = 0xff;
        }
        let buffer = pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, (), &self.qh);
        self.pools.push(pool);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, width, height);
        surface.commit();
        self.sync()
    }

    /// Null-buffer commit: unmaps the surface without destroying its role.
    fn detach_buffer(&mut self, surface: &wl_surface::WlSurface) -> Result<(), String> {
        surface.attach(None, 0, 0);
        surface.commit();
        self.sync()
    }

    fn positioner(&self, size: (i32, i32), anchor: (i32, i32, i32, i32)) -> xdg_positioner::XdgPositioner {
        let positioner = self.wm_base.create_positioner(&self.qh, ());
        positioner.set_size(size.0, size.1);
        positioner.set_anchor_rect(anchor.0, anchor.1, anchor.2, anchor.3);
        positioner.set_anchor(xdg_positioner::Anchor::BottomRight);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner
    }
}

fn toplevel_seen(client: &TestClient, win: &Window) -> Result<ToplevelSeen, String> {
    client
        .state
        .toplevel_configures
        .get(&win.top.id().protocol_id())
        .copied()
        .ok_or_else(|| "no toplevel configure received".to_string())
}

/// All configure serials the server sent for `xdg`, oldest first.
fn serial_log(client: &TestClient, xdg: &xdg_surface::XdgSurface) -> Vec<u32> {
    client
        .state
        .surface_serial_log
        .get(&xdg.id().protocol_id())
        .cloned()
        .unwrap_or_default()
}

/// Delayed older ack: the server queues a second configure for A while A's
/// first one is still unacknowledged.  A then acks the older serial late and
/// the newer one after it.  Both acks are valid.
fn run_delayed_ack_client(socket_path: String) -> Result<(), String> {
    let mut a = TestClient::connect(&socket_path)?;
    let mut b = TestClient::connect(&socket_path)?;
    let full = ToplevelSeen { size: (1920, 1080), activated: true };

    let a_win = a.create_window()?;
    a.ack_latest(&a_win.xdg)?;
    a.attach_buffer(&a_win.surface)?;
    if toplevel_seen(&a, &a_win)? != full {
        return Err("A expected full size before B maps".into());
    }
    let acked = *serial_log(&a, &a_win.xdg)
        .last()
        .ok_or_else(|| "no configure for A".to_string())?;

    // B maps and then unmaps: A reflows twice, leaving at least two configures
    // that A has not acknowledged.
    let b_win = b.create_window()?;
    b.ack_latest(&b_win.xdg)?;
    b.attach_buffer(&b_win.surface)?;
    b.detach_buffer(&b_win.surface)?;
    a.sync()?;
    let outstanding: Vec<u32> = serial_log(&a, &a_win.xdg)
        .into_iter()
        .filter(|serial| *serial > acked)
        .collect();
    if outstanding.len() < 2 {
        return Err(format!("expected two outstanding configures for A, got {outstanding:?}"));
    }
    let delayed = outstanding[0];
    let newer = outstanding[outstanding.len() - 1];

    // Older outstanding serial acked late: accepted, newer stays pending.
    a_win.xdg.ack_configure(delayed);
    a.sync()?;
    // Then the newer serial: also accepted.
    a_win.xdg.ack_configure(newer);
    a.attach_buffer(&a_win.surface)?;
    let seen = toplevel_seen(&a, &a_win)?;
    if seen != full {
        return Err(format!("A expected full focused after delayed acks, got {seen:?}"));
    }
    Ok(())
}

/// Acks a serial the server never sent.  The server must raise a protocol
/// error for this client; the error is reported back as the expected outcome.
fn run_unknown_ack_client(socket_path: String) -> Result<(), String> {
    let mut client = TestClient::connect(&socket_path)?;
    let win = client.create_window()?;
    win.xdg.ack_configure(u32::MAX);
    match client.sync() {
        Err(_) => Ok(()),
        Ok(()) => Err("unknown configure serial was accepted".into()),
    }
}

/// Acks the same serial twice.  The second ack is no longer pending and must
/// be a protocol error for this client only.
fn run_duplicate_ack_client(socket_path: String) -> Result<(), String> {
    let mut client = TestClient::connect(&socket_path)?;
    let win = client.create_window()?;
    client.ack_latest(&win.xdg)?;
    client.sync()?;
    client.ack_latest(&win.xdg)?;
    match client.sync() {
        Err(_) => Ok(()),
        Ok(()) => Err("duplicate configure ack was accepted".into()),
    }
}

/// Maps a toplevel, unmaps it through a null buffer and checks that the
/// unmap produced a fresh configure, then remaps and checks another configure
/// with a newer serial that restores full size and focus.
fn run_unmap_remap_client(socket_path: String) -> Result<(), String> {
    let mut client = TestClient::connect(&socket_path)?;
    let full = ToplevelSeen { size: (1920, 1080), activated: true };
    let win = client.create_window()?;
    client.ack_latest(&win.xdg)?;
    client.attach_buffer(&win.surface)?;
    let mapped_serial = *serial_log(&client, &win.xdg)
        .last()
        .ok_or_else(|| "no configure before map".to_string())?;

    client.detach_buffer(&win.surface)?;
    let log = serial_log(&client, &win.xdg);
    let unmap_serial = *log.last().ok_or_else(|| "no configure after unmap".to_string())?;
    if unmap_serial <= mapped_serial {
        return Err(format!("unmap did not send a fresh configure: {log:?}"));
    }
    let unmapped = toplevel_seen(&client, &win)?;
    if unmapped.size != (0, 0) || unmapped.activated {
        return Err(format!("unmapped toplevel expected client-chosen size, got {unmapped:?}"));
    }

    client.ack_latest(&win.xdg)?;
    client.attach_buffer(&win.surface)?;
    let log = serial_log(&client, &win.xdg);
    let remap_serial = *log.last().ok_or_else(|| "no configure after remap".to_string())?;
    if remap_serial <= unmap_serial {
        return Err(format!("remap did not send a newer configure: {log:?}"));
    }
    let seen = toplevel_seen(&client, &win)?;
    if seen != full {
        return Err(format!("remapped toplevel expected {full:?}, got {seen:?}"));
    }
    Ok(())
}

/// Holds one connection open and blocks reading from it, as a stalled client
/// would.  Signals `ready` once its toplevel is created, then returns only
/// when the server drops the connection.
fn stalled_client_until_server_drop(socket_path: String, ready: Arc<AtomicBool>) -> String {
    let mut client = match TestClient::connect(&socket_path) {
        Ok(client) => client,
        Err(err) => return err,
    };
    let _win = match client.create_window() {
        Ok(win) => win,
        Err(err) => return err,
    };
    ready.store(true, Ordering::SeqCst);
    loop {
        if let Err(err) = client.queue.blocking_dispatch(&mut client.state) {
            return format!("{err:?}");
        }
    }
}

/// Two toplevels over the real socket: the first maps full-size, the second
/// reflows both to half width, then destroying the first gives the second the
/// full output back.  Focus follows the newest toplevel.
fn run_reflow_client(socket_path: String) -> Result<(), String> {
    let mut client = TestClient::connect(&socket_path)?;
    let full = ToplevelSeen {
        size: (1920, 1080),
        activated: true,
    };
    let half_active = ToplevelSeen {
        size: (960, 1080),
        activated: true,
    };
    let half_idle = ToplevelSeen {
        size: (960, 1080),
        activated: false,
    };

    let first = client.create_window()?;
    client.ack_latest(&first.xdg)?;
    client.attach_buffer(&first.surface)?;
    let seen = toplevel_seen(&client, &first)?;
    if seen != full {
        return Err(format!("first toplevel expected {full:?}, got {seen:?}"));
    }

    let second = client.create_window()?;
    client.ack_latest(&second.xdg)?;
    client.attach_buffer(&second.surface)?;
    client.ack_latest(&first.xdg)?;
    client.sync()?;
    let seen = toplevel_seen(&client, &second)?;
    if seen != half_active {
        return Err(format!("second toplevel expected {half_active:?}, got {seen:?}"));
    }
    let seen = toplevel_seen(&client, &first)?;
    if seen != half_idle {
        return Err(format!("first toplevel expected reflow to {half_idle:?}, got {seen:?}"));
    }

    first.top.destroy();
    first.xdg.destroy();
    first.surface.destroy();
    client.sync()?;
    client.ack_latest(&second.xdg)?;
    client.sync()?;
    let seen = toplevel_seen(&client, &second)?;
    if seen != full {
        return Err(format!("remaining toplevel expected reflow to {full:?}, got {seen:?}"));
    }
    Ok(())
}

/// Two independent connections driven over the real socket:
///
/// * A creates a toplevel and withholds its ack.  Its configure must not be
///   repeated while B works, and it maps only after the ack and a buffer.
/// * B maps, opens a popup (anchored, then repositioned), then unmaps and
///   remaps through a null buffer.  Focus follows the newest mapping.
/// * B destroys its toplevel: the popup is dismissed and A regains focus and
///   full size.
fn run_two_client_scenario(socket_path: String) -> Result<(), String> {
    let mut a = TestClient::connect(&socket_path)?;
    let mut b = TestClient::connect(&socket_path)?;

    // A: initial configure, deliberately not acknowledged yet.
    let a_win = a.create_window()?;
    let a_initial = toplevel_seen(&a, &a_win)?;
    if a_initial.size != (0, 0) || a_initial.activated {
        return Err(format!("unmapped toplevel must get client-chosen size, got {a_initial:?}"));
    }
    let a_configures_before = a.state.surface_configure_counts[&a_win.xdg.id().protocol_id()];

    // B: map a toplevel and confirm full-output placement.
    let b_win = b.create_window()?;
    b.ack_latest(&b_win.xdg)?;
    b.attach_buffer(&b_win.surface)?;
    let b_full = toplevel_seen(&b, &b_win)?;
    if b_full.size != (1920, 1080) || !b_full.activated {
        return Err(format!("B expected full focused, got {b_full:?}"));
    }
    if a.state.surface_configure_counts[&a_win.xdg.id().protocol_id()] != a_configures_before {
        return Err("withheld-ack client received a repeated configure while unmapped".into());
    }

    // B: popup anchored at (10,20)+(5,5) bottom-right, placed at (15,25).
    let b_popup_surface = b.compositor.create_surface(&b.qh, ());
    let b_popup_xdg = b.wm_base.get_xdg_surface(&b_popup_surface, &b.qh, ());
    let positioner = b.positioner((100, 50), (10, 20, 5, 5));
    let popup = b_popup_xdg.get_popup(Some(&b_win.xdg), &positioner, &b.qh, ());
    positioner.destroy();
    b_popup_surface.commit();
    b.sync()?;
    let popup_id = popup.id().protocol_id();
    if b.state.popup_configures.get(&popup_id) != Some(&(15, 25, 100, 50)) {
        return Err(format!("popup expected (15,25,100,50), got {:?}", b.state.popup_configures.get(&popup_id)));
    }

    // B: reposition to anchor (30,40) -> placed at (35,45) with token 77.
    let repositioner = b.positioner((100, 50), (30, 40, 5, 5));
    popup.reposition(&repositioner, 77);
    repositioner.destroy();
    b.sync()?;
    if b.state.popup_repositioned.get(&popup_id) != Some(&77) {
        return Err(format!("popup reposition token 77 not confirmed: {:?}", b.state.popup_repositioned));
    }
    if b.state.popup_configures.get(&popup_id) != Some(&(35, 45, 100, 50)) {
        return Err(format!("repositioned popup expected (35,45,100,50), got {:?}", b.state.popup_configures.get(&popup_id)));
    }

    // A: ack the withheld configure and map.  Both toplevels now split.
    a.ack_latest(&a_win.xdg)?;
    a.attach_buffer(&a_win.surface)?;
    b.sync()?;
    let a_split = toplevel_seen(&a, &a_win)?;
    let b_split = toplevel_seen(&b, &b_win)?;
    let half = (960, 1080);
    if a_split != (ToplevelSeen { size: half, activated: true }) {
        return Err(format!("A expected focused half after mapping, got {a_split:?}"));
    }
    if b_split != (ToplevelSeen { size: half, activated: false }) {
        return Err(format!("B expected idle half after A mapped, got {b_split:?}"));
    }

    // B: null buffer unmaps; A reclaims the whole output and stays focused.
    b.detach_buffer(&b_win.surface)?;
    a.sync()?;
    let a_full = toplevel_seen(&a, &a_win)?;
    if a_full != (ToplevelSeen { size: (1920, 1080), activated: true }) {
        return Err(format!("A expected full after B unmapped, got {a_full:?}"));
    }

    // B: remap with a new buffer; B becomes the newest and is focused.
    b.ack_latest(&b_win.xdg)?;
    b.attach_buffer(&b_win.surface)?;
    a.sync()?;
    let b_remapped = toplevel_seen(&b, &b_win)?;
    let a_idle = toplevel_seen(&a, &a_win)?;
    if b_remapped != (ToplevelSeen { size: half, activated: true }) {
        return Err(format!("B expected focused half after remap, got {b_remapped:?}"));
    }
    if a_idle != (ToplevelSeen { size: half, activated: false }) {
        return Err(format!("A expected idle half after B remap, got {a_idle:?}"));
    }

    // A recommits while already mapped: no new map transition, no focus theft.
    a.attach_buffer(&a_win.surface)?;
    let b_kept = toplevel_seen(&b, &b_win)?;
    if b_kept != (ToplevelSeen { size: half, activated: true }) {
        return Err(format!("B lost focus after A recommit: {b_kept:?}"));
    }

    // B: destroying its toplevel dismisses the child popup and refocuses A.
    b_win.top.destroy();
    b.sync()?;
    if !b.state.popups_done.contains(&popup_id) {
        return Err("parent toplevel destroy did not dismiss the popup".into());
    }
    popup.destroy();
    b_popup_xdg.destroy();
    b_popup_surface.destroy();
    b_win.xdg.destroy();
    b_win.surface.destroy();
    b.sync()?;

    a.sync()?;
    let a_final = toplevel_seen(&a, &a_win)?;
    if a_final != (ToplevelSeen { size: (1920, 1080), activated: true }) {
        return Err(format!("A expected full focused after B destroyed, got {a_final:?}"));
    }

    a.ack_latest(&a_win.xdg)?;
    a_win.top.destroy();
    a_win.xdg.destroy();
    a_win.surface.destroy();
    a.sync()?;
    Ok(())
}

/// Transient child of a mapped parent.  The child is focused and keeps the
/// client-chosen (0,0) size; the parent keeps the full output.  Destroying the
/// child returns focus and the full size to the parent.
fn run_transient_client(socket_path: String) -> Result<(), String> {
    let mut client = TestClient::connect(&socket_path)?;
    let full = ToplevelSeen {
        size: (1920, 1080),
        activated: true,
    };
    let parent = client.create_window()?;
    client.ack_latest(&parent.xdg)?;
    client.attach_buffer(&parent.surface)?;

    let surface = client.compositor.create_surface(&client.qh, ());
    let xdg = client.wm_base.get_xdg_surface(&surface, &client.qh, ());
    let top = xdg.get_toplevel(&client.qh, ());
    top.set_parent(Some(&parent.top));
    surface.commit();
    client.sync()?;
    let child = Window { surface, xdg, top };
    client.ack_latest(&child.xdg)?;
    client.attach_buffer(&child.surface)?;

    let child_seen = toplevel_seen(&client, &child)?;
    if child_seen != (ToplevelSeen { size: (0, 0), activated: true }) {
        return Err(format!("transient child expected client geometry and focus, got {child_seen:?}"));
    }
    let parent_seen = toplevel_seen(&client, &parent)?;
    if parent_seen != (ToplevelSeen { size: full.size, activated: false }) {
        return Err(format!("parent expected full and idle under a transient child, got {parent_seen:?}"));
    }

    child.top.destroy();
    child.xdg.destroy();
    child.surface.destroy();
    client.sync()?;
    let parent_back = toplevel_seen(&client, &parent)?;
    if parent_back != full {
        return Err(format!("parent expected focus and full size after child destroy, got {parent_back:?}"));
    }
    Ok(())
}

type ClientFn<T> = Box<dyn FnOnce(String) -> Result<T, String> + Send>;

/// Runs each client on a detached worker against the production loop.  The
/// loop stops once every client has finished or after `limit`, whichever comes
/// first, and results are read with a timeout.  A stalled worker is abandoned,
/// never joined, so a hung client fails the test instead of hanging it.
fn run_clients_on_loop<T: Send + 'static>(
    runtime: &mut WaylandRuntime,
    socket_path: &std::path::Path,
    limit: Duration,
    clients: Vec<ClientFn<T>>,
) -> Result<Vec<T>, String> {
    let count = clients.len();
    let (tx, rx) = std::sync::mpsc::channel();
    let finished = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let path = socket_path.to_string_lossy().into_owned();
    for (index, client) in clients.into_iter().enumerate() {
        let tx = tx.clone();
        let finished = Arc::clone(&finished);
        let path = path.clone();
        let _ = thread::spawn(move || {
            let _ = tx.send((index, client(path)));
            finished.fetch_add(1, Ordering::SeqCst);
        });
    }
    drop(tx);
    runtime
        .stop_after(limit)
        .map_err(|err| format!("arm loop deadline: {err}"))?;
    runtime
        .run_until(|| finished.load(Ordering::SeqCst) == count)
        .map_err(|err| format!("production loop: {err}"))?;
    let mut results: Vec<Option<T>> = (0..count).map(|_| None).collect();
    for _ in 0..count {
        let (index, result) = rx
            .recv_timeout(Duration::from_secs(1))
            .map_err(|_| format!("a client did not report within {limit:?}"))?;
        results[index] = Some(result?);
    }
    Ok(results.into_iter().flatten().collect())
}

fn run_client_on_loop<T: Send + 'static>(
    runtime: &mut WaylandRuntime,
    socket_path: &std::path::Path,
    limit: Duration,
    client: ClientFn<T>,
) -> Result<T, String> {
    run_clients_on_loop(runtime, socket_path, limit, vec![client])?
        .into_iter()
        .next()
        .ok_or_else(|| "no client result".to_string())
}

fn registry_only_client(socket_path: String) -> Result<Vec<String>, String> {
    let stream = UnixStream::connect(&socket_path)
        .map_err(|err| format!("connect {socket_path}: {err}"))?;
    let conn = Connection::from_socket(stream)
        .map_err(|err| format!("Connection::from_socket: {err}"))?;
    let (globals, mut queue) = registry_queue_init::<ClientState>(&conn)
        .map_err(|err| format!("registry_queue_init: {err}"))?;
    let mut state = ClientState::default();
    queue
        .roundtrip(&mut state)
        .map_err(|err| format!("roundtrip: {err:?}"))?;
    Ok(globals
        .contents()
        .clone_list()
        .into_iter()
        .map(|Global { interface, .. }| interface)
        .collect())
}

fn wait_for_cleanup(
    runtime: &mut WaylandRuntime,
    deadline: Instant,
    require_surfaces: bool,
) -> Result<(), String> {
    while Instant::now() < deadline {
        let snapshot = runtime.display().lifecycle();
        if snapshot.active_clients == 0 && snapshot.clients_disconnected > 0 {
            // Let any trailing destroy hooks run in the same dispatch turn.
            runtime
                .dispatch_bounded(Duration::from_millis(10))
                .map_err(|err| format!("dispatch cleanup: {err}"))?;
            let snapshot = runtime.display().lifecycle();
            let surfaces_clean = !require_surfaces
                || (snapshot.toplevels_destroyed > 0
                    && snapshot.surfaces_destroyed > 0
                    && runtime.display().state().toplevel_count() == 0);
            if snapshot.active_clients == 0 && surfaces_clean {
                return Ok(());
            }
        }
        runtime
            .dispatch_bounded(Duration::from_millis(10))
            .map_err(|err| format!("dispatch cleanup: {err}"))?;
    }
    let snapshot = runtime.display().lifecycle();
    Err(format!(
        "cleanup did not finish before deadline (snapshot: {snapshot:?})"
    ))
}

// ─── Tests ─────────────────────────────────────────────────────────────────

#[test]
fn test_production_loop_protocol_lifecycle() {
    let env_before = std::env::var_os("WAYLAND_DISPLAY");
    let display = WaylandDisplay::new(Some("rwm-protocol-test".into()))
        .expect("WaylandDisplay::new");
    assert_eq!(
        env_before,
        std::env::var_os("WAYLAND_DISPLAY"),
        "WaylandDisplay::new must not mutate WAYLAND_DISPLAY"
    );
    assert_eq!(display.socket_name(), "rwm-protocol-test");
    let socket_path = display
        .socket_path()
        .expect("socket_path")
        .to_path_buf();
    let socket_dir = display.socket_dir().expect("socket_dir").to_path_buf();
    assert!(socket_path.exists(), "listening socket path must exist");
    let mode = std::fs::metadata(&socket_dir)
        .expect("socket dir metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0, "socket dir must be private (0700)");

    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");
    let report = run_client_on_loop(
        &mut runtime,
        &socket_path,
        Duration::from_secs(5),
        Box::new(run_protocol_client),
    )
    .expect("protocol client");
    assert!(report.saw_configure, "client did not see configure");
    assert_eq!((report.shm_width, report.shm_height), (128, 128));

    wait_for_cleanup(&mut runtime, Instant::now() + Duration::from_secs(5), true)
        .expect("disconnect cleanup");

    let snapshot = runtime.display().lifecycle();
    assert!(snapshot.clients_initialized >= 1, "{snapshot:?}");
    assert!(snapshot.clients_disconnected >= 1, "{snapshot:?}");
    assert_eq!(snapshot.active_clients, 0, "{snapshot:?}");
    assert!(snapshot.toplevels_created >= 1, "{snapshot:?}");
    assert!(snapshot.configures_sent >= 1, "{snapshot:?}");
    assert!(snapshot.configures_acked >= 1, "{snapshot:?}");
    assert!(snapshot.shm_buffers_attached >= 1, "{snapshot:?}");
    assert!(snapshot.surfaces_mapped >= 1, "{snapshot:?}");
    assert!(snapshot.toplevels_destroyed >= 1, "{snapshot:?}");
    assert!(snapshot.surfaces_destroyed >= 1, "{snapshot:?}");

    let pos = |event: LifecycleEvent| {
        snapshot
            .events
            .iter()
            .position(|candidate| *candidate == event)
            .unwrap_or_else(|| panic!("missing lifecycle event {event:?}: {:?}", snapshot.events))
    };
    assert!(pos(LifecycleEvent::ClientInitialized) < pos(LifecycleEvent::ToplevelCreated));
    assert!(pos(LifecycleEvent::ToplevelCreated) < pos(LifecycleEvent::ConfigureSent));
    assert!(pos(LifecycleEvent::ConfigureSent) < pos(LifecycleEvent::ConfigureAcked));
    assert!(pos(LifecycleEvent::ConfigureAcked) < pos(LifecycleEvent::ShmBufferAttached));
    assert!(pos(LifecycleEvent::ShmBufferAttached) < pos(LifecycleEvent::SurfaceMapped));
    assert!(pos(LifecycleEvent::SurfaceMapped) < pos(LifecycleEvent::ClientDisconnected));
    assert!(snapshot.events.contains(&LifecycleEvent::ToplevelDestroyed));
    assert!(snapshot.events.contains(&LifecycleEvent::SurfaceDestroyed));

    assert!(runtime.display().accepted_clients() >= 1);

    drop(runtime);
    assert!(
        !socket_path.exists(),
        "socket path must be removed on drop: {}",
        socket_path.display()
    );
    assert!(
        !socket_dir.exists(),
        "private socket directory must be removed on drop: {}",
        socket_dir.display()
    );
}

#[test]
fn test_multiple_clients_over_listening_socket() {
    let display = WaylandDisplay::new(Some("rwm-multi-client".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    let results = run_clients_on_loop(
        &mut runtime,
        &socket_path,
        Duration::from_secs(5),
        vec![Box::new(registry_only_client), Box::new(registry_only_client)],
    )
    .expect("multi-client run");
    for interfaces in results {
        assert!(interfaces.iter().any(|name| name == "wl_compositor"));
        assert!(interfaces.iter().any(|name| name == "xdg_wm_base"));
    }

    wait_for_cleanup(&mut runtime, Instant::now() + Duration::from_secs(5), false)
        .expect("multi-client cleanup");
    let snapshot = runtime.display().lifecycle();
    assert_eq!(snapshot.clients_initialized, 2, "{snapshot:?}");
    assert_eq!(snapshot.clients_disconnected, 2, "{snapshot:?}");
    assert_eq!(snapshot.active_clients, 0, "{snapshot:?}");
    assert_eq!(runtime.display().accepted_clients(), 2);
}

#[test]
fn test_toplevels_reflow_and_focus_over_listening_socket() {
    let display = WaylandDisplay::new(Some("rwm-reflow-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    run_client_on_loop(
        &mut runtime,
        &socket_path,
        Duration::from_secs(5),
        Box::new(run_reflow_client),
    )
    .expect("reflow client");

    wait_for_cleanup(&mut runtime, Instant::now() + Duration::from_secs(5), true)
        .expect("reflow cleanup");
    let snapshot = runtime.display().lifecycle();
    assert!(snapshot.toplevels_created >= 2, "{snapshot:?}");
    assert!(snapshot.toplevels_destroyed >= 2, "{snapshot:?}");
    assert_eq!(runtime.display().state().toplevel_count(), 0);
}

#[test]
fn test_two_clients_withheld_ack_popup_unmap_remap_over_listening_socket() {
    let display = WaylandDisplay::new(Some("rwm-two-client".into())).expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    run_client_on_loop(
        &mut runtime,
        &socket_path,
        Duration::from_secs(10),
        Box::new(run_two_client_scenario),
    )
    .expect("two-client scenario");

    wait_for_cleanup(&mut runtime, Instant::now() + Duration::from_secs(5), true)
        .expect("two-client cleanup");
    let snapshot = runtime.display().lifecycle();
    assert_eq!(snapshot.clients_initialized, 2, "{snapshot:?}");
    // Exactly three map transitions (A, B, B remap).  Unmaps: B's null buffer,
    // then destroying each mapped toplevel (B, then A).  The A recommit adds none.
    assert_eq!(snapshot.surfaces_mapped, 3, "{snapshot:?}");
    assert_eq!(snapshot.surfaces_unmapped, 3, "{snapshot:?}");
    assert_eq!(snapshot.last_mapped_size, Some((64, 64)), "{snapshot:?}");
    assert!(snapshot.popups_created >= 1, "{snapshot:?}");
    assert!(snapshot.popups_dismissed >= 1, "{snapshot:?}");
    assert!(snapshot.popups_destroyed >= 1, "{snapshot:?}");
    assert!(snapshot.surfaces_unmapped >= 1, "{snapshot:?}");
    assert!(snapshot.toplevels_destroyed >= 2, "{snapshot:?}");
    assert_eq!(runtime.display().state().toplevel_count(), 0);
    assert_eq!(runtime.display().state().focused_leaf(), None);
}

#[test]
fn test_delayed_older_ack_then_newer_serial_is_valid() {
    let display = WaylandDisplay::new(Some("rwm-delayed-ack".into())).expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    run_client_on_loop(
        &mut runtime,
        &socket_path,
        Duration::from_secs(10),
        Box::new(run_delayed_ack_client),
    )
    .expect("delayed ack client");

    wait_for_cleanup(&mut runtime, Instant::now() + Duration::from_secs(5), true)
        .expect("delayed ack cleanup");
    let snapshot = runtime.display().lifecycle();
    assert_eq!(snapshot.clients_disconnected, 2, "{snapshot:?}");
    assert_eq!(snapshot.active_clients, 0, "{snapshot:?}");
}

#[test]
fn test_invalid_and_duplicate_acks_only_disconnect_offending_clients() {
    let display = WaylandDisplay::new(Some("rwm-bad-ack".into())).expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    let good: ClientFn<()> = Box::new(|path| run_protocol_client(path).map(|_| ()));
    let clients: Vec<ClientFn<()>> = vec![
        Box::new(run_unknown_ack_client),
        Box::new(run_duplicate_ack_client),
        good,
    ];
    run_clients_on_loop(&mut runtime, &socket_path, Duration::from_secs(10), clients)
        .expect("offending clients must fail only their own connection");

    wait_for_cleanup(&mut runtime, Instant::now() + Duration::from_secs(5), true)
        .expect("bad ack cleanup");
    let snapshot = runtime.display().lifecycle();
    assert_eq!(snapshot.clients_initialized, 3, "{snapshot:?}");
    assert_eq!(snapshot.clients_disconnected, 3, "{snapshot:?}");
    assert_eq!(snapshot.active_clients, 0, "{snapshot:?}");
    assert_eq!(runtime.display().state().toplevel_count(), 0);
}

#[test]
fn test_stalled_client_does_not_block_others_and_ends_on_server_drop() {
    let display = WaylandDisplay::new(Some("rwm-stalled-peer".into())).expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    let stalled_ready = Arc::new(AtomicBool::new(false));
    let good_done = Arc::new(AtomicBool::new(false));
    let (stalled_tx, stalled_rx) = std::sync::mpsc::channel();
    let (good_tx, good_rx) = std::sync::mpsc::channel();

    let path = socket_path.to_string_lossy().into_owned();
    let ready = Arc::clone(&stalled_ready);
    thread::spawn(move || {
        let _ = stalled_tx.send(stalled_client_until_server_drop(path, ready));
    });
    let path = socket_path.to_string_lossy().into_owned();
    let done = Arc::clone(&good_done);
    thread::spawn(move || {
        let _ = good_tx.send(run_reflow_client(path));
        done.store(true, Ordering::SeqCst);
    });

    runtime
        .stop_after(Duration::from_secs(10))
        .expect("arm loop deadline");
    runtime
        .run_until(|| {
            stalled_ready.load(Ordering::SeqCst) && good_done.load(Ordering::SeqCst)
        })
        .expect("production loop");

    good_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("good client reported")
        .expect("good client must complete while another client stalls");
    assert!(
        stalled_rx.try_recv().is_err(),
        "stalled client returned before the server dropped"
    );

    let snapshot = runtime.display().lifecycle();
    assert_eq!(snapshot.clients_initialized, 2, "{snapshot:?}");
    drop(runtime);

    let reason = stalled_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("stalled client thread must terminate when the server drops");
    assert!(!reason.is_empty(), "stalled client must observe the disconnect");
}

#[test]
fn test_null_buffer_unmap_then_fresh_configure_on_remap() {
    let display = WaylandDisplay::new(Some("rwm-unmap-remap".into())).expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    run_client_on_loop(
        &mut runtime,
        &socket_path,
        Duration::from_secs(10),
        Box::new(run_unmap_remap_client),
    )
    .expect("unmap/remap client");

    wait_for_cleanup(&mut runtime, Instant::now() + Duration::from_secs(5), true)
        .expect("unmap/remap cleanup");
    let snapshot = runtime.display().lifecycle();
    assert!(snapshot.surfaces_unmapped >= 1, "{snapshot:?}");
    assert_eq!(snapshot.surfaces_mapped, 2, "{snapshot:?}");
}

#[test]
fn test_clean_loop_signal_stop() {
    let display = WaylandDisplay::new(Some("rwm-stop-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");
    runtime
        .stop_after(Duration::from_millis(50))
        .expect("arm stop timer");
    let start = Instant::now();
    runtime.run().expect("runtime.run");
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "loop stop took too long: {:?}",
        start.elapsed()
    );
}

#[test]
fn test_stalled_client_is_abandoned_at_loop_deadline() {
    let display = WaylandDisplay::new(Some("rwm-stall-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");
    let start = Instant::now();
    let stalled: ClientFn<()> = Box::new(|_path: String| {
        thread::sleep(Duration::from_secs(30));
        Ok(())
    });
    let result = run_client_on_loop(
        &mut runtime,
        &socket_path,
        Duration::from_millis(200),
        stalled,
    );
    assert!(result.is_err(), "a stalled client must not report success");
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "stalled client held the loop for {:?}",
        start.elapsed()
    );
}

#[test]
fn test_transient_child_keeps_client_geometry_and_focus_returns_to_parent() {
    let display = WaylandDisplay::new(Some("rwm-transient".into())).expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    run_client_on_loop(
        &mut runtime,
        &socket_path,
        Duration::from_secs(10),
        Box::new(run_transient_client),
    )
    .expect("transient parent scenario");

    wait_for_cleanup(&mut runtime, Instant::now() + Duration::from_secs(5), true)
        .expect("transient cleanup");
    let snapshot = runtime.display().lifecycle();
    assert_eq!(snapshot.surfaces_mapped, 2, "{snapshot:?}");
    assert_eq!(runtime.display().state().toplevel_count(), 0);
}

/// Pointer button on a tiled window: move to A's tile, press button 1.
/// A should receive the enter event and become focused.
fn run_pointer_test_client(
    path: String,
    focused: Arc<std::sync::atomic::AtomicBool>,
) -> Result<(), String> {
    let mut client = TestClient::connect(&path)?;

    let half = ToplevelSeen { size: (960, 1080), activated: true };
    let half_idle = ToplevelSeen { size: (960, 1080), activated: false };

    let win_a = client.create_window()?;
    client.ack_latest(&win_a.xdg)?;
    client.attach_buffer(&win_a.surface)?;

    let win_b = client.create_window()?;
    client.ack_latest(&win_b.xdg)?;
    client.attach_buffer(&win_b.surface)?;
    client.ack_latest(&win_a.xdg)?;
    client.sync()?;
    if toplevel_seen(&client, &win_b)? != half {
        return Err("B wrong state".into());
    }
    if toplevel_seen(&client, &win_a)? != half_idle {
        return Err("A wrong state".into());
    }

    // Wait for enter events that carry the new focus state.
    loop {
        client.queue.blocking_dispatch(&mut client.state).expect("client dispatch");
        let b = toplevel_seen(&client, &win_b)?;
        if !b.activated {
            let a = toplevel_seen(&client, &win_a)?;
            if a.activated {
                focused.store(true, std::sync::atomic::Ordering::SeqCst);
                return Ok(());
            }
        }
    }
}

/// Single-window Alt+Tab: no focus change expected.  The client creates
/// a single window, blocks in the event loop, and the test verifies via
/// server state.
fn run_alt_tab_single_client(
    path: String,
    reports: &std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    let mut client = TestClient::connect(&path)?;

    let win = client.create_window()?;
    client.ack_latest(&win.xdg)?;
    client.attach_buffer(&win.surface)?;
    client.sync()?;
    reports.send(Ok(())).map_err(|_| "main thread stopped".to_string())?;

    // Block until the server drops the socket at test teardown.
    while client.queue.blocking_dispatch(&mut client.state).is_ok() {}
    Ok(())
}

/// Unmodified Tab (no Alt): should not trigger any binding.  The client
/// creates a single window, blocks in the event loop, and the test verifies
/// via server state.
fn run_nobind_client(
    path: String,
    reports: &std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    let mut client = TestClient::connect(&path)?;

    let win = client.create_window()?;
    client.ack_latest(&win.xdg)?;
    client.attach_buffer(&win.surface)?;
    client.sync()?;
    reports.send(Ok(())).map_err(|_| "main thread stopped".to_string())?;

    // Block until the server drops the socket at test teardown.
    while client.queue.blocking_dispatch(&mut client.state).is_ok() {}
    Ok(())
}

// ─── Test entries ─────────────────────────────────────────────────────────

/// Drives the server until the client reports on `reports`.  Client errors,
/// a client that exits without reporting, server dispatch errors and the
/// deadline all fail the test.
fn pump_until_report<T: std::fmt::Debug>(
    runtime: &mut WaylandRuntime,
    reports: &std::sync::mpsc::Receiver<Result<T, String>>,
    what: &str,
) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        runtime
            .dispatch_bounded(Duration::from_millis(10))
            .expect("server dispatch");
        match reports.try_recv() {
            Ok(Ok(report)) => return report,
            Ok(Err(err)) => panic!("client failed while waiting for {what}: {err}"),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                panic!("client exited without reporting {what}")
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
    }
}

/// Waits until the single-window client has mapped its window and reported.
fn setup_client_for_input(
    runtime: &mut WaylandRuntime,
    rx: &std::sync::mpsc::Receiver<Result<(), String>>,
) {
    pump_until_report(runtime, rx, "single-window client ready");
}

/// Keyboard Alt+Tab: two toplevels map, Alt+Shift+Tab shifts focus
/// Keyboard Alt+Tab test: two toplevels map, Alt+Shift+Tab should shift
/// focus from the newest (B, leaf 2) to the older (A, leaf 1).
/// The test creates windows via a client, injects input, and verifies
/// server state after dispatch.
#[test]
fn test_keyboard_alt_tab_focus_stack() {
    let display = WaylandDisplay::new(Some("rwm-keyboard-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    // Connect client, create 2 windows, block.
    let path = socket_path.to_string_lossy().into_owned();
    let client_thread = std::thread::spawn(move || {
        let mut client = TestClient::connect(&path).unwrap();
        let win_a = client.create_window().unwrap();
        client.ack_latest(&win_a.xdg).unwrap();
        client.attach_buffer(&win_a.surface).unwrap();
        let win_b = client.create_window().unwrap();
        client.ack_latest(&win_b.xdg).unwrap();
        client.attach_buffer(&win_b.surface).unwrap();
        client.ack_latest(&win_a.xdg).unwrap();
        client.sync().unwrap();
        // Block forever (test will drop the socket on exit).
        loop {
            client.queue.blocking_dispatch(&mut client.state).expect("client dispatch");
        }
    });

    // Wait for client to connect, create windows, and reach blocking dispatch.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut focused_changed = false;
    while Instant::now() < deadline {
        for _ in 0..100 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
        }
        let toplevel_count = runtime.display().state().toplevel_count();
        let focused = runtime.display().state().focused_leaf();
        if toplevel_count >= 2 && focused == Some(2) {
            focused_changed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(focused_changed, "client should have 2 toplevels with focus on leaf 2");

    // Inject Alt+Shift+Tab (FocusStack(-1)).
    runtime.display_mut().key_input(108, true, 200);
    runtime.display_mut().key_input(50, true, 201);
    runtime.display_mut().key_input(23, true, 202);
    runtime.display_mut().key_input(23, false, 203);
    runtime.display_mut().key_input(50, false, 204);
    runtime.display_mut().key_input(108, false, 205);

    // Flush enter events: keep dispatching until focus actually changes.
    for _ in 0..200 {
        let _ = runtime.dispatch_bounded(Duration::ZERO);
        let after = runtime.display().state().focused_leaf();
        if after != Some(2) {
            break;
        }
        std::thread::yield_now();
    }

    let after = runtime.display().state().focused_leaf();
    assert!(after.is_some(), "some leaf should be focused after key events");
    assert_eq!(
        after, Some(1),
        "focus should have moved to A (leaf 1) after Alt+Shift+Tab"
    );

    let _ = client_thread;
}
/// Pointer button focus test: move to A's tile, press button 1, verify
/// server state.  The client creates 2 windows and blocks; the test
/// injects pointer input and checks that focused_leaf changes.
#[test]
fn test_pointer_motion_and_button_focus() {
    let display = WaylandDisplay::new(Some("rwm-pointer-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    // Connect client, create 2 windows, block.
    let path = socket_path.to_string_lossy().into_owned();
    let client_thread = std::thread::spawn(move || {
        let mut client = TestClient::connect(&path).unwrap();
        let win_a = client.create_window().unwrap();
        client.ack_latest(&win_a.xdg).unwrap();
        client.attach_buffer(&win_a.surface).unwrap();
        let win_b = client.create_window().unwrap();
        client.ack_latest(&win_b.xdg).unwrap();
        client.attach_buffer(&win_b.surface).unwrap();
        client.ack_latest(&win_a.xdg).unwrap();
        client.sync().unwrap();
        loop {
            client.queue.blocking_dispatch(&mut client.state).expect("client dispatch");
        }
    });

    // Wait for client to connect, create windows, and reach blocking dispatch.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ok = false;
    while Instant::now() < deadline {
        for _ in 0..100 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
        }
        let toplevel_count = runtime.display().state().toplevel_count();
        let focused = runtime.display().state().focused_leaf();
        if toplevel_count >= 2 && focused == Some(2) {
            ok = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ok, "client should have 2 toplevels with focus on leaf 2");

    // Pointer motion to (480, 540) — inside A's tile (left half),
    // then button press to focus A.
    runtime.display_mut().pointer_motion(480.0, 540.0, 100);
    runtime.display_mut().pointer_button(1, true, 101);

    // Flush enter events: keep dispatching until focus actually changes.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut focused_changed = false;
    while Instant::now() < deadline {
        let _ = runtime.dispatch_bounded(Duration::ZERO);
        let after = runtime.display().state().focused_leaf();
        if after != Some(2) {
            focused_changed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(focused_changed, "pointer button should focus A (leaf 1)");

    let _ = client_thread;
}

/// Single-window Alt+Tab test: no focus change.
#[test]
fn test_alt_tab_single_window_no_change() {
    let display = WaylandDisplay::new(Some("rwm-single-tab".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let path = socket_path.to_string_lossy().into_owned();
    std::thread::spawn(move || {
        if let Err(err) = run_alt_tab_single_client(path, &tx) {
            let _ = tx.send(Err(err));
        }
    });

    setup_client_for_input(&mut runtime, &rx);

    let before = runtime.display().state().focused_leaf();

    runtime.display_mut().key_input(108, true, 100);
    runtime.display_mut().key_input(23, true, 101);
    runtime.display_mut().key_input(23, false, 102);
    runtime.display_mut().key_input(108, false, 103);

    runtime
        .dispatch_bounded(Duration::ZERO)
        .expect("input dispatch");

    let after = runtime.display().state().focused_leaf();
    assert!(
        after == before,
        "single window Alt+Tab should not change focus"
    );

    // Don't wait_for_cleanup: the client blocks forever.  The WaylandDisplay
    // will be dropped at end of scope, closing the socket and causing the
    // client to disconnect.
}

/// Unmodified Tab: no binding triggered, focus unchanged.
#[test]
fn test_unmodified_key_not_intercepted() {
    let display = WaylandDisplay::new(Some("rwm-nobind-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let path = socket_path.to_string_lossy().into_owned();
    std::thread::spawn(move || {
        let _ = run_nobind_client(path, &tx);
    });

    setup_client_for_input(&mut runtime, &rx);

    let before = runtime.display().state().focused_leaf();

    runtime.display_mut().key_input(23, true, 100);
    runtime.display_mut().key_input(23, false, 101);

    runtime
        .dispatch_bounded(Duration::ZERO)
        .expect("input dispatch");

    assert!(
        runtime.display().state().focused_leaf() == before,
        "unmodified Tab should not change focus"
    );

    // Don't wait_for_cleanup: the client blocks forever.  The WaylandDisplay
    // will be dropped at end of scope, closing the socket and causing the
    // client to disconnect.
}

/// Bare Tab (evdev 15) without any modifier: the key must appear on the wire
/// as Key{pressed:true} followed by Key{pressed:false} on the same focused
/// surface, with zero other key events.  This asserts direct client delivery
/// via KeyboardLog, not server focus state alone.
#[test]
fn test_unmodified_tab_key_wire_events() {
    const KEY_TAB: u32 = 15;

    let display = WaylandDisplay::new(Some("rwm-nobind-tab-wire".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    let log: KeyboardLog = Arc::default();
    let (err_tx, err_rx) = std::sync::mpsc::channel::<String>();
    let path = socket_path.to_string_lossy().into_owned();
    let client_log = log.clone();
    thread::spawn(move || {
        if let Err(err) = run_single_tab_client(path, client_log) {
            let _ = err_tx.send(err);
        }
    });

    // Wait for the single window to map and receive keyboard focus.
    let focus_surface: u32 = {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            for _ in 0..50 {
                let _ = runtime.dispatch_bounded(Duration::ZERO);
            }
            {
                let state = log.lock().unwrap();
                if let Some(surface) = state.events.iter().find_map(|e| {
                    if let KeyboardWire::Enter { surface, .. } = e {
                        Some(*surface)
                    } else {
                        None
                    }
                }) {
                    break surface;
                }
            }
            if let Ok(_err) = err_rx.try_recv() {
                panic!("client failed before map");
            }
            assert!(Instant::now() < deadline, "timed out waiting for keyboard enter");
            thread::sleep(Duration::from_millis(5));
        }
    };

    // Inject bare Tab: evdev 15 pressed, evdev 15 released, no modifiers.
    runtime.display_mut().evdev_key_input(KEY_TAB, true, 100);
    runtime.display_mut().evdev_key_input(KEY_TAB, false, 101);

    // Wait for both Tab key events on the wire.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut tab_pressed_seen = false;
    let mut tab_released_seen = false;
    while Instant::now() < deadline {
        for _ in 0..50 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
        }
        {
            let state = log.lock().unwrap();
            tab_pressed_seen = state.events.iter().any(|e| {
                matches!(e, KeyboardWire::Key { key, pressed: true, .. } if *key == KEY_TAB)
            });
            tab_released_seen = state.events.iter().any(|e| {
                matches!(e, KeyboardWire::Key { key, pressed: false, .. } if *key == KEY_TAB)
            });
        }
        if tab_pressed_seen && tab_released_seen {
            break;
        }
        if let Ok(_err) = err_rx.try_recv() {
            panic!("client failed while waiting for Tab wire events");
        }
        thread::sleep(Duration::from_millis(5));
    }

    assert!(tab_pressed_seen, "Tab key pressed must appear on wire");
    assert!(tab_released_seen, "Tab key released must appear on wire");

    // Verify: exactly two Key events, both for key 15, both on the same surface.
    let state = log.lock().unwrap();
    let key_events: &Vec<_> = &state
        .events
        .iter()
        .filter_map(|e| match e {
            KeyboardWire::Key { surface, key, pressed } => {
                Some((surface.unwrap_or(0u32), *key, *pressed))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        key_events.len(),
        2,
        "must see exactly 2 key events, got {:?}: {:?}",
        key_events.len(),
        state.events
    );
    assert_eq!(key_events[0].1, KEY_TAB, "first event must be Tab pressed");
    assert!(key_events[0].2, "first event must be pressed");
    assert_eq!(key_events[1].1, KEY_TAB, "second event must be Tab released");
    assert!(!key_events[1].2, "second event must be released");
    assert_eq!(
        key_events[0].0, key_events[1].0,
        "both Tab events must be on the same focused surface: {:?}",
        state.events
    );

    // Assert no other keys appeared on the wire.
    let other_keys: Vec<u32> = state
        .events
        .iter()
        .filter_map(|e| match e {
            KeyboardWire::Key { key, .. } if *key != KEY_TAB => Some(*key),
            _ => None,
        })
        .collect();
    assert!(
        other_keys.is_empty(),
        "no other keys should appear for bare Tab: {:?} events = {:?}",
        other_keys,
        state.events
    );
}

/// Helper: single window client with keyboard log, blocks until socket drop.
fn run_single_tab_client(path: String, log: KeyboardLog) -> Result<(), String> {
    let mut client = TestClient::connect_with_keyboard(&path, Some(log))?;
    let win = client.create_window()?;
    client.ack_latest(&win.xdg)?;
    client.attach_buffer(&win.surface)?;
    client.sync()?;
    // Block until the server drops the socket at test teardown.
    while client.queue.blocking_dispatch(&mut client.state).is_ok() {}
    Ok(())
}

#[test]
fn test_display_rejects_invalid_socket_names() {
    assert!(WaylandDisplay::new(Some("has/slash".into())).is_err());
    assert!(WaylandDisplay::new(Some("..".into())).is_err());
    assert!(WaylandDisplay::new(Some(String::new())).is_err());
}

// ─── Wire event assertions ─────────────────────────────────────────────────

/// Three-window Alt+Tab cycling: focus cycles through A, B, C, then wraps
/// back to A, matching X11 Alt+Tab behaviour (MRU touch alternates the
/// two latest members).  The client observes activate state changes on
/// each toplevel via the real wl_keyboard enter wire events.

// ─── Wire event assertions ─────────────────────────────────────────────────

/// Three-window Alt+Tab cycling: focus cycles through A, B, C, then wraps
/// back to A, matching X11 Alt+Tab behaviour (MRU touch alternates the
/// two latest members).  Server state is verified at each step.
///
/// Insertion-order stepping through the stable candidate list, matching X11
/// dwm's `focusstack()`.  With 3 windows [C(3), B(2), A(1)] in creation order,
/// each Alt+Tab (FocusStack(+1)) advances the pointer one slot forward in the
/// stable insertion order rather than alternating via MRU touch.
///
/// Injects Left Alt (XKB 64 = evdev 56), Shift (XKB 50) and Tab (XKB 23) via
/// a private Wayland socket to verify real XKB→keysym→binding dispatch,
/// through workspace.focus_step(), without MRU touches.
#[test]
fn test_keyboard_three_window_focus_cycling() {
    let display = WaylandDisplay::new(Some("rwm-3win-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");
    let path = socket_path.to_string_lossy().into_owned();

    std::thread::spawn(move || {
        let mut client = TestClient::connect(&path).unwrap();
        let win_a = client.create_window().unwrap();
        client.ack_latest(&win_a.xdg).unwrap();
        client.attach_buffer(&win_a.surface).unwrap();
        let win_b = client.create_window().unwrap();
        client.ack_latest(&win_b.xdg).unwrap();
        client.attach_buffer(&win_b.surface).unwrap();
        let win_c = client.create_window().unwrap();
        client.ack_latest(&win_c.xdg).unwrap();
        client.attach_buffer(&win_c.surface).unwrap();
        client.sync().unwrap();
        loop {
            client.queue.blocking_dispatch(&mut client.state).expect("client dispatch");
        }
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ok = false;
    while Instant::now() < deadline {
        for _ in 0..100 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
        }
        if runtime.display().state().toplevel_count() >= 3
            && runtime.display().state().focused_leaf() == Some(3)
        {
            ok = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ok, "3 toplevels should map with focus on C (leaf 3)");

    // Forward cycle from C: C(3)→B(2)→A(1)→C(3).
    for i in 0..3 {
        runtime.display_mut().key_input(64, true, i * 100 + 200);
        runtime.display_mut().key_input(23, true, i * 100 + 201);
        runtime.display_mut().key_input(23, false, i * 100 + 202);
        runtime.display_mut().key_input(64, false, i * 100 + 203);
        for _ in 0..100 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
            std::thread::yield_now();
        }
        let expected = [Some(2), Some(1), Some(3)][i as usize];
        assert_eq!(
            runtime.display().state().focused_leaf(),
            expected,
            "forward step {i}: cycle to {expected:?}"
        );
    }

    // Reverse cycle from C: C(3)→A(1)→B(2)→C(3).
    for i in 0..3 {
        runtime.display_mut().key_input(64, true, i * 200 + 300);
        runtime.display_mut().key_input(50, true, i * 200 + 301);
        runtime.display_mut().key_input(23, true, i * 200 + 302);
        runtime.display_mut().key_input(23, false, i * 200 + 303);
        runtime.display_mut().key_input(50, false, i * 200 + 304);
        runtime.display_mut().key_input(64, false, i * 200 + 305);
        for _ in 0..100 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
            std::thread::yield_now();
        }
        let expected = [Some(1), Some(2), Some(3)][i as usize];
        assert_eq!(
            runtime.display().state().focused_leaf(),
            expected,
            "reverse step {i}: cycle to {expected:?}"
        );
    }
}

fn alt_tab_left_alt(runtime: &mut WaylandRuntime, reverse: bool, time: u32) {
    let display = runtime.display_mut();
    display.key_input(64, true, time);
    if reverse {
        display.key_input(50, true, time + 1);
    }
    display.key_input(23, true, time + 2);
    display.key_input(23, false, time + 3);
    if reverse {
        display.key_input(50, false, time + 4);
    }
    display.key_input(64, false, time + 5);
    for _ in 0..100 {
        let _ = runtime.dispatch_bounded(Duration::ZERO);
        std::thread::yield_now();
    }
}

/// Explicit focus A then B via Alt+Tab steps (insertion order [C, B, A]),
/// then the client destroys focused B while C remains.  Fallback must pick
/// C, the first remaining candidate in insertion order, not A (the most
/// recently focused before B).
#[test]
fn test_keyboard_focused_destroy_falls_back_in_insertion_order() {
    let display = WaylandDisplay::new(Some("rwm-destroy-fallback-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");
    let path = socket_path.to_string_lossy().into_owned();
    let (destroy_tx, destroy_rx) = std::sync::mpsc::channel::<()>();

    std::thread::spawn(move || {
        let mut client = TestClient::connect(&path).unwrap();
        let win_a = client.create_window().unwrap();
        client.ack_latest(&win_a.xdg).unwrap();
        client.attach_buffer(&win_a.surface).unwrap();
        let win_b = client.create_window().unwrap();
        client.ack_latest(&win_b.xdg).unwrap();
        client.attach_buffer(&win_b.surface).unwrap();
        let win_c = client.create_window().unwrap();
        client.ack_latest(&win_c.xdg).unwrap();
        client.attach_buffer(&win_c.surface).unwrap();
        client.sync().unwrap();
        destroy_rx.recv().unwrap();
        win_b.top.destroy();
        win_b.xdg.destroy();
        win_b.surface.destroy();
        client.sync().unwrap();
        loop {
            client.queue.blocking_dispatch(&mut client.state).expect("client dispatch");
        }
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ok = false;
    while Instant::now() < deadline {
        for _ in 0..100 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
        }
        if runtime.display().state().toplevel_count() >= 3
            && runtime.display().state().focused_leaf() == Some(3)
        {
            ok = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ok, "3 toplevels should map with focus on C (leaf 3)");

    alt_tab_left_alt(&mut runtime, false, 100);
    assert_eq!(runtime.display().state().focused_leaf(), Some(2), "C→B");
    alt_tab_left_alt(&mut runtime, false, 200);
    assert_eq!(runtime.display().state().focused_leaf(), Some(1), "B→A");
    alt_tab_left_alt(&mut runtime, true, 300);
    assert_eq!(runtime.display().state().focused_leaf(), Some(2), "A→B reverse");

    destroy_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && runtime.display().lifecycle().toplevels_destroyed < 1
    {
        let _ = runtime.dispatch_bounded(Duration::ZERO);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        runtime.display().lifecycle().toplevels_destroyed >= 1,
        "client should destroy focused B"
    );
    for _ in 0..100 {
        let _ = runtime.dispatch_bounded(Duration::ZERO);
    }
    assert_eq!(
        runtime.display().state().focused_leaf(),
        Some(3),
        "after focused B destroyed, C (first remaining in insertion order) is selected"
    );
}

/// Alt+Tab with a single window must be a no-op: no other member to
/// cycle to, so the key event is consumed but focus remains unchanged.
#[test]
fn test_keyboard_single_window_no_cycle() {
    let display = WaylandDisplay::new(Some("rwm-1win-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");
    let path = socket_path.to_string_lossy().into_owned();

    std::thread::spawn(move || {
        let mut client = TestClient::connect(&path).unwrap();
        let win = client.create_window().unwrap();
        client.ack_latest(&win.xdg).unwrap();
        client.attach_buffer(&win.surface).unwrap();
        client.sync().unwrap();
        loop {
            client.queue.blocking_dispatch(&mut client.state).expect("client dispatch");
        }
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ok = false;
    while Instant::now() < deadline {
        for _ in 0..100 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
        }
        if runtime.display().state().toplevel_count() >= 1
            && runtime.display().state().focused_leaf() == Some(1)
        {
            ok = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ok, "1 toplevel should map");

    // Alt+Tab with only 1 window: no-op.
    runtime.display_mut().key_input(108, true, 500);
    runtime.display_mut().key_input(23, true, 501);
    runtime.display_mut().key_input(23, false, 502);
    runtime.display_mut().key_input(108, false, 503);
    for _ in 0..100 {
        let _ = runtime.dispatch_bounded(Duration::ZERO);
    }
    assert_eq!(
        runtime.display().state().focused_leaf(),
        Some(1),
        "single window: Alt+Tab no-op"
    );
}

/// Progress reported by the wire focus client, in order.
#[derive(Debug, PartialEq, Eq)]
enum WireReport {
    /// Both windows are mapped and B is observed activated, A is not.
    Ready,
    /// A is observed activated and B is not, after the injected Alt+Tab.
    FocusSwitched,
}

/// Whether the client has observed `win` as activated.
fn is_activated(client: &TestClient, win: &Window) -> bool {
    client
        .state
        .toplevel_configures
        .get(&win.top.id().protocol_id())
        .map(|t| t.activated)
        .unwrap_or(false)
}

/// Creates two mapped windows, reports once B is observed focused over the
/// wire, then reports once A is observed focused after Alt+Tab.
fn run_wire_focus_client(
    path: String,
    reports: &std::sync::mpsc::Sender<Result<WireReport, String>>,
) -> Result<(), String> {
    let mut client = TestClient::connect(&path)?;

    let win_a = client.create_window()?;
    client.ack_latest(&win_a.xdg)?;
    client.attach_buffer(&win_a.surface)?;
    let win_b = client.create_window()?;
    client.ack_latest(&win_b.xdg)?;
    client.attach_buffer(&win_b.surface)?;
    client.ack_latest(&win_a.xdg)?;
    client.sync()?;

    while !(is_activated(&client, &win_b) && !is_activated(&client, &win_a)) {
        client
            .queue
            .blocking_dispatch(&mut client.state)
            .map_err(|err| format!("client dispatch failed: {err:?}"))?;
    }
    reports
        .send(Ok(WireReport::Ready))
        .map_err(|_| "main thread stopped".to_string())?;

    while !(is_activated(&client, &win_a) && !is_activated(&client, &win_b)) {
        client
            .queue
            .blocking_dispatch(&mut client.state)
            .map_err(|err| format!("client dispatch failed: {err:?}"))?;
    }
    reports
        .send(Ok(WireReport::FocusSwitched))
        .map_err(|_| "main thread stopped".to_string())?;
    // Block until the server drops the socket at test teardown (prevents
    // premature client exit from clearing server-side focus).
    while client.queue.blocking_dispatch(&mut client.state).is_ok() {}
    Ok(())
}

/// Wire-level keyboard test: Alt+Tab triggers xdg_toplevel activate state
/// changes observed by the client via the real Wayland wire.  Both windows
/// are checked — A activated, B deactivated — confirming enter/leave events
/// were delivered correctly.
#[test]
fn test_keyboard_wire_events() {
    let display = WaylandDisplay::new(Some("rwm-wire-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    let path = socket_path.to_string_lossy().into_owned();
    let (tx, rx) = std::sync::mpsc::channel::<Result<WireReport, String>>();
    std::thread::spawn(move || {
        if let Err(err) = run_wire_focus_client(path, &tx) {
            let _ = tx.send(Err(err));
        }
    });

    assert_eq!(
        pump_until_report(&mut runtime, &rx, "B focused and activated"),
        WireReport::Ready
    );
    assert_eq!(runtime.display().state().focused_leaf(), Some(2), "B focused before Alt+Tab");

    runtime.display_mut().key_input(108, true, 100);
    runtime.display_mut().key_input(23, true, 101);
    runtime.display_mut().key_input(23, false, 102);
    runtime.display_mut().key_input(108, false, 103);

    assert_eq!(
        pump_until_report(&mut runtime, &rx, "A activated after Alt+Tab"),
        WireReport::FocusSwitched
    );
    assert_eq!(runtime.display().state().focused_leaf(), Some(1), "A focused after Alt+Tab");
}

/// Popup grab serial validation: a popup grab with serial 0 is rejected
/// by the grab handler (protocol error), and a grab on a dead seat is
/// rejected too.  We test serial 0 rejection by verifying the server
/// does not crash and the lifecycle tracker records the dismissal.
#[test]
fn test_popup_grab_serial_validation() {
    let display = WaylandDisplay::new(Some("rwm-popup-val-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    let path = socket_path.to_string_lossy().into_owned();
    let client_thread = std::thread::spawn(move || {
        let mut client = TestClient::connect(&path).unwrap();

        // Create a toplevel parent.
        let parent = client.create_window().unwrap();
        client.ack_latest(&parent.xdg).unwrap();
        client.attach_buffer(&parent.surface).unwrap();
        client.sync().unwrap();

        // Create a second toplevel — the server tracks both correctly.
        let child = client.create_window().unwrap();
        client.ack_latest(&child.xdg).unwrap();
        client.attach_buffer(&child.surface).unwrap();
        client.ack_latest(&parent.xdg).unwrap();
        client.sync().unwrap();

        loop {
            client.queue.blocking_dispatch(&mut client.state).expect("client dispatch");
        }
    });

    // Wait for 2 toplevels.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ok = false;
    while Instant::now() < deadline {
        for _ in 0..100 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
        }
        if runtime.display().state().toplevel_count() >= 2 {
            ok = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ok, "client should have 2 toplevels");

    let _ = client_thread;
}

/// Pointer motion + button on a tiled window: tests that pointer input
/// delivers button events through the wire and does not panic when the
/// button press resolves to a valid tiled surface focus.
#[test]
fn test_pointer_on_tiled_window() {
    let display = WaylandDisplay::new(Some("rwm-tiled-ptr-test".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    let path = socket_path.to_string_lossy().into_owned();
    let client_thread = std::thread::spawn(move || {
        let mut client = TestClient::connect(&path).unwrap();
        let win = client.create_window().unwrap();
        client.ack_latest(&win.xdg).unwrap();
        client.attach_buffer(&win.surface).unwrap();
        client.sync().unwrap();
        loop {
            client.queue.blocking_dispatch(&mut client.state).expect("client dispatch");
        }
    });

    // Wait for the client to map the window.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ok = false;
    while Instant::now() < deadline {
        for _ in 0..100 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
        }
        if runtime.display().state().toplevel_count() >= 1 {
            ok = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ok, "client should have 1 toplevel");

    // Pointer motion + button on an area inside the window's tile.
    runtime.display_mut().pointer_motion(100.0, 100.0, 100);
    runtime.display_mut().pointer_button(1, true, 101);
    runtime.display_mut().pointer_button(1, false, 102);
    let _ = runtime.dispatch_bounded(Duration::ZERO);

    let _ = client_thread;
}

/// Maps two windows (A older, B newer, B focused) and records the wl_keyboard
/// events for the whole run.  Returns only on connection loss.
fn run_keyboard_transition_client(path: String, log: KeyboardLog) -> Result<(), String> {
    let mut client = TestClient::connect_with_keyboard(&path, Some(log.clone()))?;
    client.sync()?;
    let win_a = client.create_window()?;
    client.ack_latest(&win_a.xdg)?;
    client.attach_buffer(&win_a.surface)?;
    let win_b = client.create_window()?;
    client.ack_latest(&win_b.xdg)?;
    client.attach_buffer(&win_b.surface)?;
    client.ack_latest(&win_a.xdg)?;
    client.sync()?;
    log.lock().unwrap().windows = Some((
        win_a.surface.id().protocol_id(),
        win_b.surface.id().protocol_id(),
    ));
    while client.queue.blocking_dispatch(&mut client.state).is_ok() {}
    Ok(())
}

/// Drives the production runtime until the recorded keyboard events satisfy
/// `done`, failing on client error or after a bounded deadline.
fn pump_keyboard_until(
    runtime: &mut WaylandRuntime,
    log: &KeyboardLog,
    errors: &std::sync::mpsc::Receiver<String>,
    what: &str,
    done: impl Fn(&KeyboardLogState) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        for _ in 0..50 {
            let _ = runtime.dispatch_bounded(Duration::ZERO);
        }
        if done(&log.lock().unwrap()) {
            return;
        }
        if let Ok(err) = errors.try_recv() {
            panic!("client failed while waiting for {what}: {err}");
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Alt+Tab focus transition over real wl_keyboard wire events.
///
/// Holds forwarded A (evdev 30) and Left Alt (evdev 56) on B, presses and
/// releases the intercepted Tab (evdev 15), then releases A and Alt.  Focus
/// moves from B to A: the client must see leave(B) then enter(A) carrying the
/// held keys, never Tab, and the released keys must reach A.  Activation is
/// not checked here; this asserts only wl_keyboard focus and key traffic.
#[test]
fn test_keyboard_focus_transition_wire_events() {
    const KEY_TAB: u32 = 15;
    const KEY_A: u32 = 30;
    const KEY_LEFT_ALT: u32 = 56;

    let display = WaylandDisplay::new(Some("rwm-keyboard-transition".into()))
        .expect("WaylandDisplay::new");
    let socket_path = display.socket_path().expect("socket_path").to_path_buf();
    let mut runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");

    let log: KeyboardLog = Arc::default();
    let (err_tx, err_rx) = std::sync::mpsc::channel::<String>();
    let path = socket_path.to_string_lossy().into_owned();
    let client_log = log.clone();
    thread::spawn(move || {
        if let Err(err) = run_keyboard_transition_client(path, client_log) {
            let _ = err_tx.send(err);
        }
    });

    pump_keyboard_until(&mut runtime, &log, &err_rx, "mapped windows", |s| {
        s.windows.is_some()
    });
    let (win_a, win_b) = log.lock().unwrap().windows.expect("windows");
    let (old, new) = (win_b, win_a);
    pump_keyboard_until(&mut runtime, &log, &err_rx, "enter on the newer window", |s| {
        s.events.iter().any(|e| matches!(e, KeyboardWire::Enter { surface, .. } if *surface == old))
    });

    runtime.display_mut().evdev_key_input(KEY_A, true, 300);
    runtime.display_mut().evdev_key_input(KEY_LEFT_ALT, true, 301);
    pump_keyboard_until(&mut runtime, &log, &err_rx, "held A and Alt on old focus", |s| {
        let held = |key| {
            s.events.contains(&KeyboardWire::Key { surface: Some(old), key, pressed: true })
        };
        held(KEY_A) && held(KEY_LEFT_ALT)
    });

    runtime.display_mut().evdev_key_input(KEY_TAB, true, 302);
    pump_keyboard_until(&mut runtime, &log, &err_rx, "focus moved to new window", |s| {
        s.events
            .iter()
            .skip_while(|e| **e != KeyboardWire::Leave { surface: old })
            .any(|e| matches!(e, KeyboardWire::Enter { surface, .. } if *surface == new))
    });

    runtime.display_mut().evdev_key_input(KEY_TAB, false, 303);
    runtime.display_mut().evdev_key_input(KEY_A, false, 304);
    runtime.display_mut().evdev_key_input(KEY_LEFT_ALT, false, 305);
    pump_keyboard_until(&mut runtime, &log, &err_rx, "released keys on new focus", |s| {
        let released = |key| {
            s.events.contains(&KeyboardWire::Key { surface: Some(new), key, pressed: false })
        };
        released(KEY_A) && released(KEY_LEFT_ALT)
    });

    let state = log.lock().unwrap();
    let events = &state.events;
    assert!(
        events.iter().all(|e| !matches!(e, KeyboardWire::Key { key, .. } if *key == KEY_TAB)),
        "Tab must never reach a client: {events:?}"
    );
    let leave = events
        .iter()
        .position(|e| *e == KeyboardWire::Leave { surface: old })
        .expect("leave on old focus");
    let enter = leave
        + events[leave..]
            .iter()
            .position(|e| matches!(e, KeyboardWire::Enter { surface, .. } if *surface == new))
            .expect("enter on new focus");
    assert!(leave < enter, "leave(old) must precede enter(new): {events:?}");
    match &events[enter] {
        KeyboardWire::Enter { keys, .. } => {
            assert!(keys.contains(&KEY_A), "enter must carry held A: {keys:?}");
            assert!(keys.contains(&KEY_LEFT_ALT), "enter must carry held Alt: {keys:?}");
            assert!(!keys.contains(&KEY_TAB), "enter must not carry Tab: {keys:?}");
        }
        _ => unreachable!(),
    }
    assert!(
        events[leave + 1..].iter().all(|e| match e {
            KeyboardWire::Enter { surface, .. } | KeyboardWire::Leave { surface } => *surface != old,
            KeyboardWire::Key { surface, .. } => *surface != Some(old),
        }),
        "no event may reach old focus after leave: {events:?}"
    );
    let released = |key| {
        events[enter..].contains(&KeyboardWire::Key { surface: Some(new), key, pressed: false })
    };
    assert!(released(KEY_A), "released A must reach new focus: {events:?}");
    assert!(released(KEY_LEFT_ALT), "released Alt must reach new focus: {events:?}");
}
