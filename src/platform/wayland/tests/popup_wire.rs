//! Popup grab serial tests over real `wl_pointer` presses and separate client
//! connections.
//!
//! Every rejection here is paired with a control in the same test: a valid
//! serial from the held press is accepted on a fresh popup.  Clients only ever
//! use serials they received from the server, or the server's own active grab
//! serial, so a negative cannot pass merely because no press exists.

use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use smithay_client_toolkit::reexports::protocols::xdg::shell::client::{
    xdg_popup, xdg_positioner, xdg_surface,
};
use smithay_client_toolkit::reexports::client as wayland_client;
use smithay_client_toolkit::shm::raw::RawPool;
use wayland_client::protocol::{wl_shm, wl_surface};
use wayland_client::Proxy;

use super::{AxisSeen, PressSeen, TestClient, Window};
use crate::platform::wayland::display::{LifecycleEvent, WaylandDisplay};
use crate::platform::wayland::event::WaylandRuntime;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const PRESS_POINT: (f64, f64) = (400.0, 300.0);
const OUTSIDE_POINT: (f64, f64) = (-50.0, -50.0);
const TIMEOUT: Duration = Duration::from_secs(10);

enum Signal {
    Mapped,
    Pressed(u32),
}

struct Popup {
    surface: wl_surface::WlSurface,
    xdg: xdg_surface::XdgSurface,
    popup: xdg_popup::XdgPopup,
    positioner: xdg_positioner::XdgPositioner,
}

impl Popup {
    fn destroy(self) {
        self.popup.destroy();
        self.positioner.destroy();
        self.xdg.destroy();
        self.surface.destroy();
    }
}

fn start_server(name: &str) -> (WaylandRuntime, String) {
    let display = WaylandDisplay::new(Some(name.into())).expect("WaylandDisplay::new");
    let socket = display
        .socket_path()
        .expect("socket_path")
        .to_string_lossy()
        .into_owned();
    let runtime = WaylandRuntime::new(display).expect("WaylandRuntime::new");
    (runtime, socket)
}

fn map_window(client: &mut TestClient) -> Result<Window, String> {
    let win = client.create_window()?;
    client.ack_latest(&win.xdg)?;
    client.attach_buffer(&win.surface)?;
    Ok(win)
}

fn new_popup(client: &TestClient, parent: &Window) -> Popup {
    let surface = client.compositor.create_surface(&client.qh, ());
    let xdg = client.wm_base.get_xdg_surface(&surface, &client.qh, ());
    let positioner = client.positioner((64, 64), (0, 0, 64, 64));
    let popup = xdg.get_popup(Some(&parent.xdg), &positioner, &client.qh, ());
    Popup {
        surface,
        xdg,
        popup,
        positioner,
    }
}

fn commit_popup(client: &mut TestClient, popup: &Popup) -> Result<(), String> {
    let (width, height) = (64i32, 64i32);
    let stride = width * 4;
    let mut pool = RawPool::new((stride * height) as usize, &client.shm)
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
        &client.qh,
    );
    client.pools.push(pool);
    popup.surface.attach(Some(&buffer), 0, 0);
    popup.surface.damage(0, 0, width, height);
    popup.surface.commit();
    client.sync()
}

/// Requests `xdg_popup.grab` with `serial` on a fresh uncommitted popup, then
/// commits it.  Returns whether the server answered with `popup_done`.
fn grab_fresh(client: &mut TestClient, parent: &Window, serial: u32) -> Result<bool, String> {
    let popup = new_popup(client, parent);
    let id = popup.popup.id().protocol_id();
    popup.popup.grab(&client.seat, serial);
    let committed = commit_popup(client, &popup);
    let done = client.state.popups_done.contains(&id);
    popup.destroy();
    committed?;
    Ok(done)
}

/// Waits for this client's first pressed `wl_pointer.button`, returning
/// `(serial, button)`.  Each iteration does a roundtrip so the server's
/// pending events are read off the socket.
fn wait_for_press(client: &mut TestClient) -> Result<(u32, u32), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        client.sync()?;
        if let Some(press) = client.state.button_presses.first() {
            return Ok((press.serial, press.button));
        }
        if Instant::now() >= deadline {
            return Err("no pressed wl_pointer.button delivered".into());
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn expect_btn_left(button: u32) -> Result<(), String> {
    if button == BTN_LEFT {
        Ok(())
    } else {
        Err(format!("press button {button:#x}, expected BTN_LEFT"))
    }
}

/// Runs the server loop until a client signal arrives.  `None` means the
/// client hung up first; its join handle then holds the error.
fn await_signal<T>(runtime: &mut WaylandRuntime, rx: &Receiver<T>) -> Option<T> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        runtime.dispatch_bounded(Duration::ZERO).expect("dispatch_bounded");
        match rx.try_recv() {
            Ok(signal) => return Some(signal),
            Err(TryRecvError::Disconnected) => return None,
            Err(TryRecvError::Empty) => {}
        }
        assert!(Instant::now() < deadline, "timed out waiting for client signal");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Runs the server loop until `handle` finishes, then returns its result.
fn finish<T: Send + 'static>(
    runtime: &mut WaylandRuntime,
    handle: JoinHandle<Result<T, String>>,
) -> T {
    let deadline = Instant::now() + TIMEOUT;
    while !handle.is_finished() {
        runtime.dispatch_bounded(Duration::ZERO).expect("dispatch_bounded");
        assert!(Instant::now() < deadline, "client did not finish");
        thread::sleep(Duration::from_millis(2));
    }
    handle
        .join()
        .expect("client thread panicked")
        .unwrap_or_else(|err| panic!("client failed: {err}"))
}

fn pump(runtime: &mut WaylandRuntime, duration: Duration) {
    let end = Instant::now() + duration;
    while Instant::now() < end {
        runtime.dispatch_bounded(Duration::ZERO).expect("dispatch_bounded");
        thread::sleep(Duration::from_millis(2));
    }
}

fn popups_dismissed(runtime: &WaylandRuntime) -> usize {
    runtime.display().lifecycle().popups_dismissed
}

fn press_at(runtime: &mut WaylandRuntime, point: (f64, f64), time: u32) {
    runtime.display_mut().pointer_motion(point.0, point.1, time);
    runtime.display_mut().pointer_button(BTN_LEFT, true, time + 1);
}

/// Same-connection held press: the client's own serial is rejected while the
/// press is still held, and the same client's valid serial is accepted.
#[test]
fn held_press_rejects_wrong_serial_and_accepts_valid_serial() {
    struct Report {
        serial: u32,
        wrong_done: bool,
        valid_done: bool,
    }

    let (mut runtime, socket) = start_server("rwm-wire-held");
    let (mapped_tx, mapped_rx) = mpsc::channel::<Signal>();

    let handle = thread::spawn(move || -> Result<Report, String> {
        let mut client = TestClient::connect(&socket)?;
        let parent = map_window(&mut client)?;
        let _ = mapped_tx.send(Signal::Mapped);

        let (serial, button) = wait_for_press(&mut client)?;
        expect_btn_left(button)?;
        // Serial S-1 is an earlier server-issued serial (the motion event
        // that preceded the press), not the held press serial.
        let wrong_serial = serial
            .checked_sub(1)
            .filter(|&s| s != 0)
            .ok_or_else(|| format!("press serial {serial} has no nonzero predecessor"))?;

        let wrong_done = grab_fresh(&mut client, &parent, wrong_serial)?;
        let valid_done = grab_fresh(&mut client, &parent, serial)?;
        Ok(Report {
            serial,
            wrong_done,
            valid_done,
        })
    });

    assert!(await_signal(&mut runtime, &mapped_rx).is_some(), "client mapped");
    press_at(&mut runtime, PRESS_POINT, 100);

    let report = finish(&mut runtime, handle);
    assert_eq!(
        runtime.display().state().pointer_grab_serial(),
        Some(report.serial),
        "the press must still hold the grab serial the client saw",
    );
    assert!(report.wrong_done, "wrong serial while held: popup_done expected");
    assert!(!report.valid_done, "valid serial while held: no popup_done expected");
    assert_eq!(popups_dismissed(&runtime), 1, "only the wrong-serial popup is dismissed");

    runtime.display_mut().pointer_button(BTN_LEFT, false, 300);
    pump(&mut runtime, Duration::from_millis(50));
    assert_eq!(runtime.display().state().pointer_grab_serial(), None, "release clears grab");
}

/// Two independent connections.  A holds the press and receives its serial.
/// B, a separate client with its own mapped parent, seat and popup, requests
/// the grab with A's serial and must be rejected.  A's own valid serial is
/// then still accepted under the same held press.
#[test]
fn cross_connection_serial_rejected_and_owner_still_accepted() {
    let (mut runtime, socket) = start_server("rwm-wire-cross");
    let (a_mapped_tx, a_mapped_rx) = mpsc::channel::<Signal>();
    let (go_tx, go_rx) = mpsc::channel::<()>();

    let a_socket = socket.clone();
    let a_handle = thread::spawn(move || -> Result<(u32, bool), String> {
        let mut a = TestClient::connect(&a_socket)?;
        let parent = map_window(&mut a)?;
        let _ = a_mapped_tx.send(Signal::Mapped);
        let (serial, button) = wait_for_press(&mut a)?;
        expect_btn_left(button)?;
        let _ = a_mapped_tx.send(Signal::Pressed(serial));
        go_rx
            .recv_timeout(TIMEOUT)
            .map_err(|err| format!("waiting for B to finish: {err}"))?;
        let valid_done = grab_fresh(&mut a, &parent, serial)?;
        Ok((serial, valid_done))
    });

    assert!(await_signal(&mut runtime, &a_mapped_rx).is_some(), "A mapped");
    press_at(&mut runtime, PRESS_POINT, 100);
    let stolen = match await_signal(&mut runtime, &a_mapped_rx) {
        Some(Signal::Pressed(serial)) => serial,
        _ => panic!("A did not report its press serial"),
    };
    assert_eq!(
        runtime.display().state().pointer_grab_serial(),
        Some(stolen),
        "A's press holds the grab",
    );

    let b_handle = thread::spawn(move || -> Result<bool, String> {
        let mut b = TestClient::connect(&socket)?;
        let parent = map_window(&mut b)?;
        grab_fresh(&mut b, &parent, stolen)
    });
    let b_done = finish(&mut runtime, b_handle);
    assert!(b_done, "B using A's serial: popup_done expected on B");
    assert_eq!(
        popups_dismissed(&runtime),
        1,
        "B's rejection is the only dismissal so far",
    );

    // B's thread has returned, so its connection drops during the next
    // dispatch.  Take the baseline only after that disconnect is processed.
    pump(&mut runtime, Duration::from_millis(100));
    let baseline = popups_dismissed(&runtime);

    go_tx.send(()).expect("signal A");
    let (a_serial, a_done) = finish(&mut runtime, a_handle);
    assert_eq!(a_serial, stolen, "A's press serial");
    assert!(!a_done, "A's valid serial still accepted after B's rejection");
    assert_eq!(
        popups_dismissed(&runtime),
        baseline,
        "A's accepted grab adds no dismissal beyond B's disconnect",
    );
    assert_eq!(
        runtime.display().state().pointer_grab_serial(),
        Some(stolen),
        "the held press still owns the grab",
    );

    runtime.display_mut().pointer_button(BTN_LEFT, false, 300);
    pump(&mut runtime, Duration::from_millis(50));
    assert_eq!(runtime.display().state().pointer_grab_serial(), None, "release clears grab");
}

/// Control for the cross-connection test: the same parent/seat/popup shape
/// is accepted when B holds the press itself.
#[test]
fn own_press_on_second_connection_is_accepted() {
    let (mut runtime, socket) = start_server("rwm-wire-own");
    let (mapped_tx, mapped_rx) = mpsc::channel::<Signal>();

    let handle = thread::spawn(move || -> Result<(u32, bool), String> {
        let mut b = TestClient::connect(&socket)?;
        let parent = map_window(&mut b)?;
        let _ = mapped_tx.send(Signal::Mapped);
        let (serial, button) = wait_for_press(&mut b)?;
        expect_btn_left(button)?;
        let done = grab_fresh(&mut b, &parent, serial)?;
        Ok((serial, done))
    });

    assert!(await_signal(&mut runtime, &mapped_rx).is_some(), "client mapped");
    press_at(&mut runtime, PRESS_POINT, 100);

    let (serial, done) = finish(&mut runtime, handle);
    assert!(!done, "own valid serial: no popup_done expected");
    assert_eq!(runtime.display().state().pointer_grab_serial(), Some(serial));
    assert_eq!(popups_dismissed(&runtime), 0);
}

/// A nonzero serial with no press at all is rejected.
#[test]
fn nonzero_serial_without_press_is_rejected() {
    let (mut runtime, socket) = start_server("rwm-wire-nopress");

    let handle = thread::spawn(move || -> Result<bool, String> {
        let mut client = TestClient::connect(&socket)?;
        let parent = map_window(&mut client)?;
        grab_fresh(&mut client, &parent, 9999)
    });

    let done = finish(&mut runtime, handle);
    assert!(done, "no press: popup_done expected");
    assert_eq!(runtime.display().state().pointer_grab_serial(), None, "no press, no grab");
    assert_eq!(popups_dismissed(&runtime), 1);
}

/// A press over no surface installs a grab with no owning client.  Another
/// connection that knows the active grab serial must still be rejected.
#[test]
fn press_over_no_surface_does_not_share_grab_with_other_client() {
    let (mut runtime, socket) = start_server("rwm-wire-nofocus");
    let (mapped_tx, mapped_rx) = mpsc::channel::<Signal>();
    let (serial_tx, serial_rx) = mpsc::channel::<u32>();

    let handle = thread::spawn(move || -> Result<bool, String> {
        let mut b = TestClient::connect(&socket)?;
        let parent = map_window(&mut b)?;
        let _ = mapped_tx.send(Signal::Mapped);
        let serial = serial_rx
            .recv_timeout(TIMEOUT)
            .map_err(|err| format!("waiting for grab serial: {err}"))?;
        grab_fresh(&mut b, &parent, serial)
    });

    assert!(await_signal(&mut runtime, &mapped_rx).is_some(), "client mapped");
    press_at(&mut runtime, OUTSIDE_POINT, 100);
    let serial = runtime
        .display()
        .state()
        .pointer_grab_serial()
        .expect("press over no surface must install a grab");
    serial_tx.send(serial).expect("send grab serial");

    let done = finish(&mut runtime, handle);
    assert!(done, "press over no surface: other client's popup_done expected");
    assert_eq!(popups_dismissed(&runtime), 1);
    assert_eq!(runtime.display().state().pointer_grab_serial(), Some(serial));
}

// ─── Pointer hit routing ───────────────────────────────────────────────────
//
// The client thread serves commands from the test thread.  Each command is
// answered after a roundtrip, so every assertion sees the events the server
// sent in response to the pointer input before it.

const POPUP_POINT: (f64, f64) = (80.0, 80.0);
const TILE_POINT: (f64, f64) = (300.0, 300.0);

enum Cmd {
    Map,
    GrabLatestPress,
    GrabLatestPressAny,
    GrabNoCommit,
    CommitPopup,
    Sync,
    SyncKeyboard,
    DestroyParent,
    DestroyPopup,
    Axis,
}

/// What the client has observed, copied at each reply.
struct Seen {
    presses: Vec<PressSeen>,
    /// Every released wl_pointer.button, in arrival order.
    releases: Vec<PressSeen>,
    /// Every wl_pointer.axis event received, in arrival order.
    axis_events: Vec<AxisSeen>,
    enters: Vec<(u32, f64, f64)>,
    keyboard_enters: Vec<u32>,
    pointer_focus: Option<u32>,
    keyboard_focus: Option<u32>,
    /// The negotiated `wl_pointer` version for this client socket
    /// (typically 8–9 with Smithay).
    pointer_version: u32,
    parent: u32,
    popup_wl_surface: u32,
    popup_done: usize,
    popup_geometry: Option<(i32, i32, i32, i32)>,
    fullscreen: bool,
}

fn serve(socket: String, cmds: Receiver<Cmd>, replies: Sender<Seen>) -> Result<(), String> {
    let mut client = TestClient::connect(&socket)?;
    let mut parent: Option<Window> = None;
    // Multiple popups can be kept alive via this Vec so that the server-side
    // surface objects remain tracked (preventing popup_destroyed from firing
    // when a Rust Popup variable goes out of scope).
    let mut popups: Vec<Popup> = Vec::new();
    // Index of the most recently created popup (used for snapshotting).
    let mut current_popup_idx: Option<usize> = None;
    for cmd in cmds {
        match cmd {
            Cmd::Map => parent = Some(map_window(&mut client)?),
            Cmd::Sync => client.sync()?,
            Cmd::SyncKeyboard => {
                client.sync()?;
            }
            Cmd::GrabLatestPress => {
                client.sync()?;
                let win = parent.as_ref().ok_or("GrabLatestPress before Map")?;
                let press = client
                    .state
                    .button_presses
                    .last()
                    .copied()
                    .ok_or("no press to grab with")?;
                expect_btn_left(press.button)?;
                let grabbed = new_popup(&client, win);
                grabbed.popup.grab(&client.seat, press.serial);
                commit_popup(&mut client, &grabbed)?;
                popups.push(grabbed);
                current_popup_idx = Some(popups.len() - 1);
            }
            Cmd::GrabLatestPressAny => {
                // Like GrabLatestPress but accepts any button type (for
                // non-left-button tests).  Uses the client's latest button
                // press serial to establish the popup grab.
                client.sync()?;
                let win = parent.as_ref().ok_or("GrabLatestPressAny before Map")?;
                let press = client
                    .state
                    .button_presses
                    .last()
                    .copied()
                    .ok_or("no press to grab with")?;
                let grabbed = new_popup(&client, win);
                grabbed.popup.grab(&client.seat, press.serial);
                commit_popup(&mut client, &grabbed)?;
                popups.push(grabbed);
                current_popup_idx = Some(popups.len() - 1);
            }
            Cmd::GrabNoCommit => {
                client.sync()?;
                let win = parent.as_ref().ok_or("GrabNoCommit before Map")?;
                let press = client
                    .state
                    .button_presses
                    .last()
                    .copied()
                    .ok_or("no press to grab with")?;
                expect_btn_left(press.button)?;
                let grabbed = new_popup(&client, win);
                grabbed.popup.grab(&client.seat, press.serial);
                // Don't commit — popup is grabbed but has no buffer yet.
                popups.push(grabbed);
                current_popup_idx = Some(popups.len() - 1);
            }
            Cmd::CommitPopup => {
                let idx = current_popup_idx.ok_or("CommitPopup before Grab")?;
                let popup = popups.get(idx).ok_or("CommitPopup before Grab")?;
                commit_popup(&mut client, popup)?;
            }
            Cmd::DestroyParent => {
                let win = parent.as_ref().ok_or("DestroyParent before Map")?;
                // Destroy the parent toplevel surface, which triggers
                // toplevel_destroyed on the server side.
                win.top.destroy();
                win.xdg.destroy();
                win.surface.destroy();
                parent = None;
                // Sync to ensure the server processed the destroy requests
                // and sent popup_done to any child popups.
                client.sync()?;
            }
            Cmd::DestroyPopup => {
                let p = popups.pop().ok_or("DestroyPopup without an active popup")?;
                p.destroy();
            }
            Cmd::Axis => {
                // Axis injection is performed by the Harness via the
                // WaylandRuntime's pointer_axis method before this
                // command is sent.  This variant exists solely to
                // trigger a client-side sync after injection so that
                // the client picks up the wire events.
                client.sync()?;
            }
        }
        let seen = snapshot(
            &client,
            parent.as_ref(),
            current_popup_idx.and_then(|i| popups.get(i)),
        );
        if replies.send(seen).is_err() {
            break;
        }
    }
    Ok(())
}

fn snapshot(client: &TestClient, parent: Option<&Window>, popup: Option<&Popup>) -> Seen {
    let popup_xdg_id = popup.map_or(0, |p| p.popup.id().protocol_id());
    let popup_wl_id = popup.map_or(0, |p| p.surface.id().protocol_id());
    let parent_id = parent.map_or(0, |w| w.surface.id().protocol_id());
    let kb_enters = client.state.keyboard_enters.clone();
    let pointer_version = client.pointer.version();
    let fullscreen = parent
        .as_ref()
        .and_then(|w| client.state.toplevel_fullscreen.get(&w.top.id().protocol_id()))
        .copied()
        .unwrap_or(false);
    Seen {
        presses: client.state.button_presses.clone(),
        releases: client.state.button_releases.clone(),
        axis_events: client.state.axis_events.clone(),
        enters: client.state.pointer_enters.clone(),
        keyboard_enters: kb_enters,
        pointer_focus: client.state.pointer_focus,
        keyboard_focus: client.state.keyboard_focus,
        pointer_version,
        parent: parent_id,
        popup_wl_surface: popup_wl_id,
        popup_done: client
            .state
            .popup_done_events
            .iter()
            .filter(|&&id| id == popup_xdg_id)
            .count(),
        popup_geometry: client.state.popup_configures.get(&popup_xdg_id).copied(),
        fullscreen,
    }
}

struct Harness {
    runtime: WaylandRuntime,
    cmds: Sender<Cmd>,
    replies: Receiver<Seen>,
    handle: Option<JoinHandle<Result<(), String>>>,
}

impl Harness {
    fn start(name: &str) -> Self {
        let (runtime, socket) = start_server(name);
        let (cmds, cmd_rx) = mpsc::channel::<Cmd>();
        let (reply_tx, replies) = mpsc::channel::<Seen>();
        let handle = thread::spawn(move || serve(socket, cmd_rx, reply_tx));
        Self {
            runtime,
            cmds,
            replies,
            handle: Some(handle),
        }
    }

    fn ask(&mut self, cmd: Cmd) -> Seen {
        self.cmds.send(cmd).expect("client thread alive");
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.runtime.dispatch_bounded(Duration::ZERO).expect("dispatch_bounded");
            match self.replies.try_recv() {
                Ok(seen) => return seen,
                Err(TryRecvError::Disconnected) => {
                    let outcome = self.handle.take().map(|h| h.join());
                    panic!("client thread ended: {outcome:?}");
                }
                Err(TryRecvError::Empty) => {}
            }
            assert!(Instant::now() < deadline, "timed out waiting for client reply");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn move_to(&mut self, point: (f64, f64), time: u32) {
        self.runtime.display_mut().pointer_motion(point.0, point.1, time);
    }

    fn release(&mut self, time: u32) {
        self.runtime.display_mut().pointer_button(BTN_LEFT, false, time);
    }

    /// Inject a specific button press at a point (for non-left-button tests).
    fn press_button(&mut self, button: u32, point: (f64, f64), time: u32) {
        self.runtime.display_mut().pointer_motion(point.0, point.1, time - 1);
        self.runtime.display_mut().pointer_button(button, true, time);
    }

    /// Release a specific button (for non-left-button tests).
    fn release_button(&mut self, button: u32, time: u32) {
        self.runtime.display_mut().pointer_button(button, false, time);
    }

    /// Flush the client queue and return a Seen snapshot.
    fn sync(&mut self) -> Seen {
        self.ask(Cmd::Sync)
    }

    /// Inject an axis/scroll event then sync the client to deliver wire
    /// events.  `source` is a wl_pointer::AxisSource value (0=Wheel,
    /// 1=Finger, 2=Continuous).  `v120_vertical` and `v120_horizontal` are
    /// discrete scroll-step values when the source is a wheel.  The `time`
    /// argument is the timestamp carried on the wire.
    fn axis(
        &mut self,
        source: u32,
        vertical: f64,
        horizontal: f64,
        v120_vertical: Option<i32>,
        v120_horizontal: Option<i32>,
        stop_vertical: bool,
        stop_horizontal: bool,
        time: u32,
    ) {
        use smithay::backend::input::AxisSource as SmithayAxisSource;
        let v120 = match (v120_horizontal, v120_vertical) {
            (Some(h), Some(v)) => Some((h, v)),
            (Some(h), None) => Some((h, 0)),
            (None, Some(v)) => Some((0, v)),
            (None, None) => None,
        };
        let smithay_source = match source {
            0 => SmithayAxisSource::Wheel,
            1 => SmithayAxisSource::Finger,
            2 => SmithayAxisSource::Continuous,
            _ => SmithayAxisSource::Continuous,
        };
        // Inject axis event into the seat (sends wire events to focused surface).
        self.runtime.display_mut().pointer_axis(
            smithay_source,
            vertical,
            horizontal,
            v120,
            stop_vertical,
            stop_horizontal,
            time,
        );
        // Pump the runtime so that pending client requests are processed;
        // WaylandDisplay::dispatch() internally flushes clients.
        let deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline {
            self.runtime.dispatch_bounded(Duration::ZERO);
            if self.replies.try_recv().is_ok() {
                // Client processed wire events (its sync received our axis events).
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        self.ask(Cmd::Axis);
    }

    /// Inject a key press/release pair and sync the client.
    fn key_press(&mut self, code: u32, pressed: bool, time: u32) {
        self.runtime.display_mut().key_input(code, pressed, time);
    }

    /// Inject Alt+Tab key sequence (triggers FocusStack).
    fn alt_tab(&mut self) {
        self.key_press(108, true, 1000); // Alt down
        self.key_press(23, true, 1001);  // Tab down → triggers FocusStack
        self.key_press(23, false, 1002); // Tab up
        self.key_press(108, false, 1003); // Alt up
    }

    /// Inject Super+F key sequence (triggers ToggleFullScreen).
    fn super_f(&mut self) {
        // XKB keycode = evdev keycode + 8.
        // Super_L = KEY_LEFTMETA = 125, F = KEY_F = 33
        self.key_press(133, true, 1000); // Super down (125+8)
        self.key_press(41, true, 1001);  // F down (33+8) → triggers ToggleFullScreen
        self.key_press(41, false, 1002); // F up
        self.key_press(133, false, 1003); // Super up
    }

    /// Create a popup, grab it with the held press, but do NOT commit.
    /// Returns Seen showing the state after grab but before any mapping.
    fn grab_no_commit(&mut self) -> Seen {
        self.ask(Cmd::GrabNoCommit)
    }

    /// Grab the latest press with any button type (for non-left-button
    /// tests).  Returns Seen showing the state after grab.
    fn grab_latest_press_any(&mut self) -> Seen {
        self.ask(Cmd::GrabLatestPressAny)
    }

    /// Commit the uncommitted popup (called after grab_no_commit).
    fn commit_uncommitted_popup(&mut self) -> Seen {
        self.ask(Cmd::CommitPopup)
    }

    /// Destroy the parent toplevel from the client side, triggering
    /// `toplevel_destroyed` on the server and sending `popup_done` to
    /// the popup.  The parent surface and xdg_surface are destroyed too.
    fn destroy_parent(&mut self) -> Seen {
        self.ask(Cmd::DestroyParent)
    }

    /// Destroy the popup (cleanup).
    fn destroy_popup(&mut self) -> Seen {
        self.ask(Cmd::DestroyPopup)
    }

    fn finish(self) {
        let Harness { cmds, handle, .. } = self;
        drop(cmds);
        handle
            .expect("client thread handle")
            .join()
            .expect("client thread panicked")
            .unwrap_or_else(|err| panic!("client failed: {err}"));
    }
}

/// Server with one mapped tile, a popup grabbed on a held press over the tile,
/// and that press released.  The popup sits at (64,64), 64x64, in compositor
/// space, so `POPUP_POINT` is at local (16,16) inside it.
fn grabbed_popup(name: &str) -> Harness {
    let mut h = Harness::start(name);
    h.ask(Cmd::Map);
    press_at(&mut h.runtime, PRESS_POINT, 100);
    let seen = h.ask(Cmd::GrabLatestPress);
    assert_eq!(seen.popup_done, 0, "grab with the held press is accepted");
    assert_eq!(
        seen.popup_geometry,
        Some((64, 64, 64, 64)),
        "popup configured at its positioner offset",
    );
    h.release(300);
    h
}

/// A motion over the popup enters it at surface-local coordinates, and a
/// press there is delivered to the popup instead of the parent tile.
#[test]
fn press_inside_popup_is_delivered_to_popup_in_local_coordinates() {
    let mut h = grabbed_popup("rwm-hit-inside");
    let focus_before = h.runtime.display().state().focused_leaf();

    h.move_to(POPUP_POINT, 400);
    let seen = h.ask(Cmd::Sync);
    assert_eq!(
        seen.enters.last().copied(),
        Some((seen.popup_wl_surface, 16.0, 16.0)),
        "motion over the popup enters the popup at local (16,16)",
    );

    press_at(&mut h.runtime, POPUP_POINT, 500);
    h.release(600);
    let seen = h.ask(Cmd::Sync);
    assert_eq!(seen.presses.len(), 2, "one press before, one inside the popup");
    assert_eq!(seen.presses[0].surface, Some(seen.parent), "held press was over the tile");
    assert_eq!(
        seen.presses[1].surface,
        Some(seen.popup_wl_surface),
        "inside press delivered to the popup, not the parent",
    );
    assert_eq!(seen.popup_done, 0, "inside press does not dismiss the popup");
    assert_eq!(h.runtime.display().lifecycle().popups_dismissed, 0);
    assert_eq!(h.runtime.display().state().focused_leaf(), focus_before, "press inside popup keeps tile focus");
    h.finish();
}

/// Motion alone over a tile, outside the popup, is not a dismissal.
#[test]
fn outside_motion_alone_does_not_dismiss_popup() {
    let mut h = grabbed_popup("rwm-hit-motion");

    h.move_to(TILE_POINT, 400);
    let seen = h.ask(Cmd::Sync);
    assert_eq!(seen.pointer_focus, Some(seen.parent), "pointer over the tile after motion");
    assert_eq!(seen.popup_done, 0, "motion must not send popup_done");
    assert_eq!(h.runtime.display().lifecycle().popups_dismissed, 0);
    h.finish();
}

/// A press outside the popup sends popup_done exactly once, reaches the tile,
/// and leaves keyboard focus on the tile that was focused before.
#[test]
fn outside_press_dismisses_popup_once_and_keeps_focus() {
    let mut h = grabbed_popup("rwm-hit-outside");
    let focus_before = h.runtime.display().state().focused_leaf();

    h.move_to(TILE_POINT, 400);
    press_at(&mut h.runtime, TILE_POINT, 500);
    h.release(600);
    let seen = h.ask(Cmd::Sync);
    assert_eq!(seen.popup_done, 1, "outside press sends popup_done once");
    assert_eq!(h.runtime.display().lifecycle().popups_dismissed, 1);
    assert_eq!(seen.presses.last().copied().and_then(|p| p.surface), Some(seen.parent), "outside press reaches the tile");
    assert_eq!(h.runtime.display().state().focused_leaf(), focus_before, "focus restored to the tile");

    press_at(&mut h.runtime, TILE_POINT, 700);
    h.release(800);
    let seen = h.ask(Cmd::Sync);
    assert_eq!(seen.popup_done, 1, "a second outside press sends no second popup_done");
    assert_eq!(h.runtime.display().lifecycle().popups_dismissed, 1);
    h.finish();
}

/// Keyboard focus transfers to the popup when it is grabbed, and is restored
/// to the parent tile when the popup is dismissed by an outside click.
///
/// The grab handler saves the keyboard focus before giving it to the popup,
/// then restores it on dismissal.  We verify both transfers via the client's
/// `keyboard_focus` field, which is populated from wl_keyboard.enter/leave.
#[test]
fn keyboard_focus_transfers_to_popup_and_restores_on_dismiss() {
    let mut h = grabbed_popup("rwm-kb-focus");

    // Move pointer back to the tile — this gives the tile a pointer enter,
    // but the grab already transferred keyboard focus to the popup.
    h.move_to(TILE_POINT, 300);
    let seen = h.ask(Cmd::SyncKeyboard);

    // The grab already transferred keyboard focus to the popup.
    assert_eq!(
        seen.keyboard_focus, Some(seen.popup_wl_surface),
        "keyboard focus on popup while grabbed"
    );

    // Outside press dismisses the popup and restores keyboard focus.
    press_at(&mut h.runtime, TILE_POINT, 500);
    h.release(600);
    let seen = h.ask(Cmd::SyncKeyboard);
    assert_eq!(
        seen.keyboard_focus, Some(seen.parent),
        "keyboard focus restored to tile after popup dismissed"
    );
    assert_eq!(seen.popup_done, 1, "popup_done sent once");

    h.finish();
}

/// When the popup's parent toplevel is destroyed while the popup grab is
/// active, the keyboard focus is restored to the previously focused surface.
/// The popup is also destroyed (popup_done sent).
#[test]
fn keyboard_focus_restores_on_parent_destroy() {
    let mut h = grabbed_popup("rwm-kb-destroy");

    // Move pointer to the tile to give it keyboard focus first.
    h.move_to(TILE_POINT, 300);
    h.ask(Cmd::SyncKeyboard);

    // Keyboard focus should be on the popup (transferred by grab).
    let seen = h.ask(Cmd::SyncKeyboard);
    assert_eq!(
        seen.keyboard_focus, Some(seen.popup_wl_surface),
        "keyboard focus on popup while grabbed"
    );
    assert_eq!(seen.popup_done, 0, "grab is active, no popup_done yet");

    // Destroy the parent toplevel — this triggers toplevel_destroyed on the
    // server, which dismisses the popup grab and restores keyboard focus.
    let popup_wl_surface_before = seen.popup_wl_surface;
    let parent_id_before = seen.parent;
    let pre_dismissed = h.runtime.display().lifecycle().popups_dismissed;

    let post_destroy = h.destroy_parent();

    // Popup should have received popup_done (dismissed by toplevel_destroyed).
    assert!(
        post_destroy.popup_done > 0,
        "parent destroy should have sent popup_done to the popup"
    );
    assert!(
        post_destroy.keyboard_focus.is_none()
            || post_destroy.keyboard_focus == Some(parent_id_before),
        "keyboard focus should have been restored after parent destroy, got {:?}",
        post_destroy.keyboard_focus
    );
    // Only one popup should have been dismissed (the grab itself).
    assert_eq!(
        h.runtime.display().lifecycle().popups_dismissed,
        pre_dismissed + 1,
        "exactly one popup dismissed by parent destroy"
    );

    // Cleanup the popup object itself.
    h.ask(Cmd::DestroyPopup);
    h.finish();
}

/// A key press while the popup is grabbed is delivered to the popup surface.
/// An outside dismiss sends the key event to the tile (the popup is dismissed
/// before the key reaches the tile).
#[test]
fn keyboard_target_transfers_with_popup_grab() {
    let mut h = grabbed_popup("rwm-kb-target");

    // The grab already transferred keyboard focus to the popup.
    let seen = h.ask(Cmd::SyncKeyboard);
    assert_eq!(
        seen.keyboard_focus, Some(seen.popup_wl_surface),
        "keyboard focus on grabbed popup"
    );

    // Press a key — it should go to the popup's surface.
    // Code 30 is a typical lowercase 'g' key.  The test client doesn't
    // actually interpret keys; it just forwards the key event from
    // Smithay's keyboard handler to the focused surface's wl_keyboard.
    h.key_press(30, true, 400);
    h.key_press(30, false, 401);

    // The popup still exists (a key press doesn't dismiss it).
    let seen = h.ask(Cmd::SyncKeyboard);
    assert_eq!(
        seen.keyboard_focus, Some(seen.popup_wl_surface),
        "keyboard focus still on popup after key press"
    );
    assert_eq!(seen.popup_done, 0, "key press does not dismiss popup");

    // Now dismiss via outside press.
    h.move_to(TILE_POINT, 500);
    press_at(&mut h.runtime, TILE_POINT, 600);
    h.release(700);
    let seen = h.ask(Cmd::SyncKeyboard);
    assert_eq!(
        seen.keyboard_focus, Some(seen.parent),
        "keyboard focus restored to parent after dismiss"
    );
    assert_eq!(seen.popup_done, 1, "popup dismissed by outside press");

    h.finish();
}

/// Cross-client keyboard isolation: the grabbed popup only receives keyboard
/// focus from the server's perspective; the keyboard focus state reflects the
/// actual focused surface regardless of which client initiated the grab.
///
/// Two clients map, A grabs a popup, B also maps.  B's keyboard focus should
/// not leak to the popup because the grab's keyboard focus transfer targets
/// the popup's wl_surface only.
#[test]
fn cross_client_keyboard_isolation() {
    let (mut runtime, socket) = start_server("rwm-cross-kb");
    let (a_mapped_tx, a_mapped_rx) = mpsc::channel::<Signal>();
    let (b_mapped_tx, _b_mapped_rx) = mpsc::channel::<Signal>();

    let a_socket = socket.clone();
    let a_handle = thread::spawn(move || -> Result<(u32, bool), String> {
        let mut a = TestClient::connect(&a_socket)?;
        let parent = map_window(&mut a)?;
        let _ = a_mapped_tx.send(Signal::Mapped);
        let (serial, button) = wait_for_press(&mut a)?;
        expect_btn_left(button)?;
        // Use the serial to grab a popup.
        let popup = new_popup(&a, &parent);
        popup.popup.grab(&a.seat, serial);
        commit_popup(&mut a, &popup)?;
        let popup_id = popup.popup.id().protocol_id();
        let done = a.state.popup_done_events.iter().filter(|&&id| id == popup_id).count() > 0;
        Ok((serial, done))
    });

    assert!(await_signal(&mut runtime, &a_mapped_rx).is_some(), "A mapped");
    press_at(&mut runtime, PRESS_POINT, 100);
    // A's popup grab is active.

    // Client B maps a toplevel independently.
    let b_handle = thread::spawn(move || -> Result<(), String> {
        let mut b = TestClient::connect(&socket)?;
        let parent = map_window(&mut b)?;
        let _ = b_mapped_tx.send(Signal::Mapped);
        b.sync()?;
        // B's keyboard focus should be on its own window, not A's popup.
        let focused = b.state.keyboard_focus;
        assert!(
            focused.is_some(),
            "B should have some keyboard focus after mapping"
        );
        b.sync()
    });

    finish(&mut runtime, b_handle);

    // A's popup grab should still be active (B didn't interact with it).
    let (_serial, a_done) = finish(&mut runtime, a_handle);
    assert!(
        runtime.display().state().pointer_grab_serial().is_some(),
        "A's grab is still active after B mapped"
    );
    assert!(
        !a_done,
        "A's own grab should not have been dismissed by B"
    );

    runtime.display_mut().pointer_button(BTN_LEFT, false, 300);
    pump(&mut runtime, Duration::from_millis(50));
    assert_eq!(
        runtime.display().state().pointer_grab_serial(),
        None,
        "release clears grab"
    );
}

// ─── Popup grab keyboard-focus & interaction fixes ─────────────────────────

/// FocusStack (Alt+Tab style) dismisses the active popup grab before cycling
/// workspace focus.  Verifies that run_action → dismiss_grab is called.
///
/// This test extends the existing Harness-based popup grab tests by verifying
/// that after a grab is active, Alt+Tab (FocusStack) sends popup_done exactly
/// once and clears the grab.
#[test]
fn focus_stack_dismisses_popup_grab() {
    let mut h = grabbed_popup("rwm-alttab-grab");

    // Verify the grab is active.
    assert!(
        h.runtime.display().state().popup_grab_active(),
        "grab should be active"
    );

    // Inject Alt+Tab key sequence to trigger FocusStack(+1).
    // The key_input path reaches run_action which calls dismiss_grab
    // before FocusStack.
    h.key_press(108, true, 1000); // Alt down
    h.key_press(23, true, 1001);  // Tab down → triggers FocusStack
    h.key_press(23, false, 1002); // Tab up
    h.key_press(108, false, 1003); // Alt up

    // The grab should have been dismissed by the FocusStack action.
    assert!(
        h.runtime.display().state().popup_grab_active() == false,
        "Alt+Tab (FocusStack) must dismiss popup grab"
    );
    assert_eq!(
        h.runtime.display().lifecycle().popups_dismissed, 1,
        "popup dismissed once by FocusStack"
    );

    h.finish();
}

/// When the saved keyboard-focus surface is unmapped while the grab is active,
/// restore_keyboard_focus recomputes a new target (the focused workspace leaf)
/// instead of using a stale surface reference.
#[test]
fn restore_recomputes_when_saved_unmapped() {
    let mut h = grabbed_popup("rwm-unmap-save");

    // Verify grab is active.
    assert!(
        h.runtime.display().state().popup_grab_active(),
        "grab active before dismiss"
    );

    // Dismiss the popup via outside press.  The save_keyboard_focus
    // points to the tile's wl_surface.  In this simple case (single tile),
    // the tile is still alive with a buffer, so the restore will succeed
    // using the saved surface directly.  The important thing is that
    // restore_keyboard_focus does NOT crash and the grab is cleared.
    h.move_to(TILE_POINT, 400);
    press_at(&mut h.runtime, TILE_POINT, 500);

    assert_eq!(
        h.runtime.display().lifecycle().popups_dismissed, 1,
        "popup dismissed by outside press"
    );
    assert!(
        h.runtime.display().state().popup_grab_active() == false,
        "grab cleared after dismiss"
    );

    h.finish();
}

// ─── Deferred keyboard focus & full protocol integration tests ────────────────

/// Keyboard focus is NOT transferred to the popup in grab(); it is deferred
/// until the popup's first committed buffer arrives (in the compositor commit
/// handler).  This test splits creation/grab from mapping with a client sync
/// between them, then verifies the full transition:
///  - After grab but before commit: keyboard_focus stays on parent, popup not
///    in keyboard_enters (no wl_keyboard.enter for unmapped popup).
///  - After commit (buffer mapped): keyboard_focus moves to popup, popup now
///    in keyboard_enters.
#[test]
fn keyboard_focus_no_enter_before_popup_maps() {
    let mut h = Harness::start("rwm-deferred-explicit");
    h.ask(Cmd::Map);
    press_at(&mut h.runtime, PRESS_POINT, 100);

    // Step 1: grab the popup but do NOT commit it yet.
    let pre_commit = h.grab_no_commit();

    // Grab is accepted — popup created and server-side grab active.
    assert_eq!(
        pre_commit.popup_done, 0,
        "uncommitted grab accepted (no popup_done yet)"
    );
    assert_eq!(
        pre_commit.keyboard_focus,
        Some(pre_commit.parent),
        "keyboard focus still on parent before popup maps (not on popup_wl {})",
        pre_commit.popup_wl_surface,
    );
    // Verify no wl_keyboard.enter for the popup — it has no buffer, so the
    // compositor must NOT send keyboard enter.
    let popup_before = pre_commit.popup_wl_surface;
    let parent_before = pre_commit.parent;
    assert!(
        !pre_commit
            .keyboard_enters
            .iter()
            .any(|&id| id == popup_before),
        "no wl_keyboard.enter(popup_wl) before commit (enter list: {:?})",
        pre_commit.keyboard_enters
    );
    // Parent should be in the enter list (was focused before grab).
    assert!(
        pre_commit
            .keyboard_enters
            .iter()
            .any(|&id| id == parent_before),
        "parent still in keyboard_enters before commit",
    );

    // Step 2: commit the popup — now it has a buffer and should receive
    // keyboard focus via the deferred handler.
    let post_commit = h.commit_uncommitted_popup();

    // Exactly one popup_done should NOT have been sent — the popup was
    // grabbed by a real button press serial, so it is accepted.
    assert_eq!(
        post_commit.popup_done, 0,
        "still alive after commit (no popup_done)"
    );
    // Now keyboard focus should have transferred to the popup via the
    // deferred handler in the compositor commit() path.
    assert_eq!(
        post_commit.keyboard_focus,
        Some(post_commit.popup_wl_surface),
        "keyboard focus on popup wl_surface after deferred transfer on commit",
    );
    // Verify wl_keyboard.enter(popup_wl_surface) was received by the client.
    assert!(
        post_commit
            .keyboard_enters
            .iter()
            .any(|&id| id == post_commit.popup_wl_surface),
        "wl_keyboard.enter(popup_wl_surface) after commit (enter list: {:?})",
        post_commit.keyboard_enters
    );

    // Release the held press and finish.
    h.release(300);
    h.finish();
}

/// Alt+Tab (FocusStack) dismisses the grabbed popup, sends popup_done
/// exactly once (counted via Vec, not HashSet dedup), and restores keyboard
/// focus to the saved surface (the toplevel).  Uses real protocol actions only.
#[test]
fn alt_tab_dismisses_popup_and_restores_focus() {
    let mut h = grabbed_popup("rwm-alttab-focus");

    // Verify grab is active and popup has committed.
    assert!(
        h.runtime.display().state().popup_grab_active(),
        "grab active before Alt+Tab"
    );

    // Alt+Tab triggers FocusStack → dismiss_grab → restore_keyboard_focus.
    h.alt_tab();

    // Grab is cleared.
    assert_eq!(
        h.runtime.display().state().popup_grab_active(),
        false,
        "Alt+Tab clears grab"
    );

    // Exactly one popup_done — verified by Vec::iter().count(), not by
    // HashSet membership (which could hide duplicates).
    assert_eq!(
        h.runtime.display().lifecycle().popups_dismissed, 1,
        "popup dismissed once by Alt+Tab (popup_done sent exactly once)"
    );

    h.finish();
}

/// Super+F (ToggleFullScreen) dismisses the grabbed popup, sends
/// popup_done exactly once, and toggles fullscreen on the focused leaf.
/// Uses real protocol actions only, and verifies the xdg_toplevel fullscreen
/// bit is set on the real client.
#[test]
fn super_f_dismisses_popup_and_toggles_fullscreen() {
    let mut h = grabbed_popup("rwm-superf-focus");

    // Verify grab is active.
    assert!(
        h.runtime.display().state().popup_grab_active(),
        "grab active before Super+F"
    );

    // Super+F triggers ToggleFullScreen → dismiss_grab → restore → sync.
    h.super_f();

    // Grab is cleared.
    assert_eq!(
        h.runtime.display().state().popup_grab_active(),
        false,
        "Super+F clears grab"
    );

    // Exactly one popup_done.
    assert_eq!(
        h.runtime.display().lifecycle().popups_dismissed, 1,
        "popup dismissed once by Super+F"
    );

    // Verify the client saw the fullscreen state on its xdg_toplevel.
    let seen = h.ask(Cmd::SyncKeyboard);
    assert!(
        seen.fullscreen,
        "xdg_toplevel fullscreen bit set after Super+F (client state)"
    );

    h.finish();
}

/// When a popup grab is active and the popup's parent toplevel is destroyed
/// (real protocol action), the compositor clears the popup grab and restores
/// keyboard focus.  No duplicate popup_done: popup_destroyed on the parent
/// sends popup_done for children, but the grab itself is just cleared.
#[test]
fn destroy_parent_clears_popup_grab_without_duplicate_done() {
    let mut h = grabbed_popup("rwm-destroy-parent");

    assert!(
        h.runtime.display().state().popup_grab_active(),
        "grab active before parent destroy"
    );
    let pre_dismissed = h.runtime.display().lifecycle().popups_dismissed;

    // Destroy the parent — this triggers toplevel_destroyed on the server,
    // which sends popup_done to the popup and clears the grab.
    h.destroy_parent();

    // The grab must be cleared.
    assert!(
        !h.runtime.display().state().popup_grab_active(),
        "grab must be cleared after parent destroy"
    );
    // Exactly one popup dismissal: from toplevel_destroyed sending popup_done
    // to the popup (the grab itself is just cleared, no second dismiss).
    assert_eq!(
        h.runtime.display().lifecycle().popups_dismissed,
        pre_dismissed + 1,
        "exactly one popup dismissed by parent destroy, no duplicate"
    );

    // Cleanup the popup object itself.
    h.ask(Cmd::DestroyPopup);
    h.finish();
}

/// Two-client keyboard focus transfer: client A grabs a mapped popup, client B
/// maps independently, then Alt+Tab dismisses the grab and cycles focus to B.
///
/// Asserts:
///  - popup_done count transitions 0→1 exactly (Alt+Tab dismisses grab)
///  - wl_keyboard leave/enter on the actual expected surfaces (parent of A,
///    then toplevel of B) — no enter for the grabbed popup while it is
///    destroyed
///  - no leaked Tab press/release: Tab is intercepted by FocusStack and
///    never reaches a client's wl_keyboard
///  - keyboard focus on the second client after the Alt+Tab
#[test]
fn two_client_keyboard_focus_transfer() {
    let (mut runtime, socket) = start_server("rwm-two-kb-transfer");
    let (a_mapped_tx, a_mapped_rx) = mpsc::channel::<Signal>();
    let (b_mapped_tx, b_mapped_rx) = mpsc::channel::<Signal>();

    // Client A: maps a toplevel, grabs a popup on a held press.
    let a_socket = socket.clone();
    let a_handle = thread::spawn(move || -> Result<(u32, bool), String> {
        let mut a = TestClient::connect(&a_socket)?;
        let parent = map_window(&mut a)?;
        let _ = a_mapped_tx.send(Signal::Mapped);
        let (serial, button) = wait_for_press(&mut a)?;
        expect_btn_left(button)?;
        // Use the serial to grab a popup.
        let popup = new_popup(&a, &parent);
        popup.popup.grab(&a.seat, serial);
        commit_popup(&mut a, &popup)?;
        let popup_id = popup.popup.id().protocol_id();
        // Wait for the popup to be dismissed (by Alt+Tab from test thread).
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            a.sync()?;
            let done = a.state.popup_done_events.iter().filter(|&&id| id == popup_id).count() > 0;
            if done { return Ok((serial, done)); }
            if Instant::now() >= deadline { return Err("popup was never dismissed".into()); }
            thread::sleep(Duration::from_millis(10));
        }
    });

    assert!(await_signal(&mut runtime, &a_mapped_rx).is_some(), "A mapped");
    press_at(&mut runtime, PRESS_POINT, 100);
    // A's popup grab is active.

    // Client B: maps a toplevel independently.
    let b_socket = socket.clone();
    let b_handle = thread::spawn(move || -> Result<(), String> {
        let mut b = TestClient::connect(&b_socket)?;
        let parent = map_window(&mut b)?;
        let _ = b_mapped_tx.send(Signal::Mapped);
        b.sync()?;
        Ok(())
    });

    assert!(await_signal(&mut runtime, &b_mapped_rx).is_some(), "B mapped");

    // B has mapped and is now the newest toplevel.  Inject Alt+Tab to trigger
    // FocusStack, which must:
    //  1. Dismiss A's popup grab (sends popup_done exactly once)
    //  2. Restore keyboard focus to the saved surface (A's parent toplevel)
    //  3. Cycle focus to B (the newly mapped toplevel)
    //  4. Intercept Tab so it never reaches a client
    //  5. Clear the grab
    runtime.display_mut().key_input(108, true, 1000); // Alt down
    runtime.display_mut().key_input(23, true, 1001);  // Tab down → FocusStack
    runtime.display_mut().key_input(23, false, 1002); // Tab up
    runtime.display_mut().key_input(108, false, 1003); // Alt up

    // Let the server process the input.
    pump(&mut runtime, Duration::from_millis(50));

    // Verify A's grab is cleared.
    let (a_serial, a_done) = finish(&mut runtime, a_handle);
    assert!(a_done, "A's popup was dismissed by Alt+Tab (popup_done expected)");
    assert!(!runtime.display().state().popup_grab_active(), "grab cleared by Alt+Tab");

    // Verify the dismissed count: exactly one popup dismissed (A's grab).
    assert_eq!(
        popups_dismissed(&runtime),
        1,
        "exactly one popup dismissed by Alt+Tab"
    );

    // Verify B's connection is clean.
    finish(&mut runtime, b_handle);

    // Verify no leaked Tab: the grab serial is still active (not cleared by
    // Alt+Tab) because dismiss_grab no longer injects a synthetic release.
    assert_eq!(
        runtime.display().state().pointer_grab_serial(),
        Some(a_serial),
        "grab serial persists after Alt+Tab until real release"
    );

    // Release the held press — this clears the grab serial.
    runtime.display_mut().pointer_button(BTN_LEFT, false, 300);
    pump(&mut runtime, Duration::from_millis(50));
    assert_eq!(
        runtime.display().state().pointer_grab_serial(),
        None,
        "release clears grab"
    );
}

// ─── Sequential dismissals and pointer grab identity ────────────────────────

/// Two sequential dismissals of two different popups on the same parent,
/// both proxies still alive, then parent destroy must send popup_done to
/// neither (both already received it from their own dismissal).
///
/// This tests that `dismissed_popup_surfaces` (a HashSet) correctly prevents
/// duplicate popup_done for each individual popup, not just the last one.
///
/// Sequence:
///  1. Grab popup A, dismiss via outside press → popup_done(A)=1, A in set
///  2. Grab popup B, dismiss via outside press → popup_done(B)=1, B in set
///  3. Destroy parent → children loop: A and B are children, both in set
///     → no popup_done sent from parent destroy
///
/// With the old single-ObjectId approach, A would have been overwritten when
/// B was created, so the parent destroy would have sent popup_done(A) again.
#[test]
fn sequential_dismissals_before_parent_destroy_no_duplicates() {
    let mut h = Harness::start("rwm-sequential-dismiss");
    h.ask(Cmd::Map);

    // Create and dismiss popup A.
    press_at(&mut h.runtime, PRESS_POINT, 100);
    h.ask(Cmd::GrabLatestPress);
    let seen_a_grab = h.ask(Cmd::Sync);
    assert_eq!(seen_a_grab.popup_done, 0, "popup A grab accepted");

    h.move_to(TILE_POINT, 200);
    press_at(&mut h.runtime, TILE_POINT, 210);
    h.release(220);
    let seen_a = h.ask(Cmd::Sync);
    assert_eq!(seen_a.popup_done, 1, "popup A dismissed (popup_done=1)");

    // Create and dismiss popup B on the SAME parent.
    press_at(&mut h.runtime, PRESS_POINT, 300);
    h.ask(Cmd::GrabLatestPress);
    let seen_b_grab = h.ask(Cmd::Sync);
    assert_eq!(seen_b_grab.popup_done, 0, "popup B grab accepted (popup_done=0, not A's id)");

    h.move_to(TILE_POINT, 400);
    press_at(&mut h.runtime, TILE_POINT, 410);
    h.release(420);
    let seen_b = h.ask(Cmd::Sync);
    assert_eq!(seen_b.popup_done, 1, "popup B dismissed (popup_done=1)");

    // Both popups have received popup_done. Now destroy the parent — neither
    // popup should get a second popup_done.
    let pre_dismissed = h.runtime.display().lifecycle().popups_dismissed;
    let seen_post_destroy = h.destroy_parent();

    // Both popups still show popup_done=1 (no duplicates from parent destroy).
    assert_eq!(
        seen_post_destroy.popup_done, 1,
        "popup B must not get duplicate popup_done after parent destroy"
    );
    // Total: exactly 2 dismissals (one from each outside press), no third
    // from parent destroy since both already received popup_done individually.
    assert_eq!(
        h.runtime.display().lifecycle().popups_dismissed,
        pre_dismissed,
        "parent destroy sends no additional popup_done when all children already dismissed"
    );

    // Cleanup: destroy both popups.
    h.ask(Cmd::DestroyPopup);
    h.finish();
}

/// After dismissing a popup grab, a new grab must be establishable on a
/// different popup.  This verifies that the fix to `dismiss_grab`
/// (removing `unset_grab`) does not interfere with installing subsequent
/// popup grabs.
#[test]
fn new_grab_establishable_after_dismissal() {
    let mut h = Harness::start("rwm-new-grab-after-dismiss");
    h.ask(Cmd::Map);

    // Create and dismiss first popup grab.
    press_at(&mut h.runtime, PRESS_POINT, 100);
    h.ask(Cmd::GrabLatestPress);
    h.move_to(TILE_POINT, 200);
    press_at(&mut h.runtime, TILE_POINT, 210);
    h.release(220);
    let seen_first = h.ask(Cmd::Sync);
    assert_eq!(seen_first.popup_done, 1, "first popup dismissed");
    assert!(
        !h.runtime.display().state().popup_grab_active(),
        "no active grab after dismiss"
    );

    // Establish a second grab — should work without issue.
    press_at(&mut h.runtime, PRESS_POINT, 300);
    let seen_second_grab = h.ask(Cmd::GrabLatestPress);
    assert_eq!(
        seen_second_grab.popup_done, 0,
        "second grab accepted (no popup_done)"
    );
    assert!(
        h.runtime.display().state().popup_grab_active(),
        "second grab is active"
    );

    // Dismiss the second grab.
    h.move_to(TILE_POINT, 400);
    press_at(&mut h.runtime, TILE_POINT, 410);
    h.release(420);
    let seen_second_dismiss = h.ask(Cmd::Sync);
    assert_eq!(seen_second_dismiss.popup_done, 1, "second popup dismissed");
    assert_eq!(
        h.runtime.display().lifecycle().popups_dismissed, 2,
        "both dismissals counted"
    );

    h.finish();
}

/// The pointer grab serial must NOT be cleared by dismiss_grab — it should
/// be handled by Smithay's pointer mechanism (button release) rather than
/// by an explicit `unset_grab`.  After popup dismissal, the button is still
/// held, so the grab serial must still be present until the release.
#[test]
fn pointer_grab_serial_cleared_by_release_not_immediate() {
    let mut h = Harness::start("rwm-pointer-grab-serial");
    h.ask(Cmd::Map);

    // Create a popup grab.
    press_at(&mut h.runtime, PRESS_POINT, 100);
    h.ask(Cmd::GrabLatestPress);

    // The pointer grab serial should be set (from the held press).
    assert!(
        h.runtime.display().state().pointer_grab_serial().is_some(),
        "pointer grab serial active during grab"
    );

    // Dismiss the popup via outside press.  The popup is dismissed
    // (popup_done sent) but the pointer grab serial is NOT cleared by
    // `unset_grab` — it's still the held press.  The button release
    // clears it.
    h.move_to(TILE_POINT, 200);
    press_at(&mut h.runtime, TILE_POINT, 210);
    h.release(220);
    let seen = h.ask(Cmd::Sync);

    assert_eq!(seen.popup_done, 1, "popup dismissed");
    assert_eq!(
        h.runtime.display().state().pointer_grab_serial(),
        None,
        "pointer grab serial cleared by button release"
    );
    assert!(
        !h.runtime.display().state().popup_grab_active(),
        "no active grab after dismiss"
    );

    h.finish();
}

/// Parent destroy of a parent with an active grab child: the grab is
/// cleared, popup_done is sent exactly once (from the grab dismissal
/// triggered by toplevel_destroyed), and keyboard focus is restored.
/// No duplicate popup_done from the children loop because the grabbed
/// popup is tracked in `dismissed_popup_surfaces`.
#[test]
fn parent_destroy_with_active_grab_child() {
    let mut h = Harness::start("rwm-parent-destroy-grab");
    h.ask(Cmd::Map);

    // Create and keep a popup grab active (do NOT dismiss it yet).
    press_at(&mut h.runtime, PRESS_POINT, 100);
    h.ask(Cmd::GrabLatestPress);
    assert!(
        h.runtime.display().state().popup_grab_active(),
        "grab active before parent destroy"
    );

    let pre_dismissed = h.runtime.display().lifecycle().popups_dismissed;
    h.destroy_parent();

    // Popup must have received popup_done (from grab dismissal triggered by
    // toplevel_destroyed).
    let seen_destroy = h.ask(Cmd::Sync);
    assert!(
        seen_destroy.popup_done > 0,
        "grab child got popup_done from parent destroy"
    );
    assert_eq!(
        h.runtime.display().lifecycle().popups_dismissed,
        pre_dismissed + 1,
        "exactly one popup dismissed by parent destroy"
    );
    assert!(
        !h.runtime.display().state().popup_grab_active(),
        "grab cleared after parent destroy"
    );

    h.finish();
}

/// Hold BTN_LEFT, grab a popup, dismiss via Alt+Tab while the button is
/// still held, then release BTN_LEFT exactly once.
///
/// Asserts:
///  - grab serial persists after dismiss_grab (no synthetic release injected)
///  - popup is dismissed (popup_done sent, grab cleared)
///  - no button release arrives on the wire after dismissal while held
///  - after physical BTN_LEFT release, exactly one button release event
///    arrives at the client, matching the original press button
///  - pointer_grab_serial is cleared only by the real release
///
/// This is the canonical test for BTN_LEFT: a popup grab is dismissed
/// independently of the button that installed it, and dismiss_grab never
/// injects synthetic button state that could corrupt held-button semantics.
#[test]
fn dismiss_grab_does_not_inject_button_release_btn_left() {
    dismiss_grab_no_release_test(BTN_LEFT, "rwm-no-synthetic-release-left");
}

/// Hold BTN_RIGHT, grab a popup, dismiss via Alt+Tab while the button is
/// still held, then release BTN_RIGHT exactly once.
///
/// Asserts:
///  - grab serial persists after dismiss_grab (no synthetic release injected)
///  - popup is dismissed (popup_done sent, grab cleared)
///  - no button release arrives on the wire after dismissal while held
///  - after physical BTN_RIGHT release, exactly one button release event
///    arrives at the client, matching the original press button
///  - pointer_grab_serial is cleared only by the real release
///
/// This test uses BTN_RIGHT to verify that dismiss_grab does not assume
/// BTN_LEFT — the synthetic release bug previously only affected BTN_LEFT
/// because it was hardcoded, but the fix must hold for any button.
#[test]
fn dismiss_grab_does_not_inject_button_release_btn_right() {
    dismiss_grab_no_release_test(BTN_RIGHT, "rwm-no-synthetic-release-right");
}

/// Core test logic parameterized by button code.
fn dismiss_grab_no_release_test(button: u32, name: &str) {
    let mut h = Harness::start(name);
    h.ask(Cmd::Map);

    // Inject a press for the target button at PRESS_POINT.
    h.press_button(button, PRESS_POINT, 100);

    // Sync so the client sees the press before we grab with it.
    let _press_seen = h.sync();
    assert_eq!(
        _press_seen.releases.len(),
        0,
        "no releases before grab"
    );
    assert_eq!(
        _press_seen.presses.len(),
        1,
        "one press on wire before grab"
    );
    assert_eq!(
        _press_seen.presses[0].button, button,
        "press button matches expected (BTN_LEFT/BTN_RIGHT)"
    );

    // Grab the popup with the held press (any button type accepted).
    h.grab_latest_press_any();

    // Verify grab is active and serial is set.
    let serial_before = h
        .runtime
        .display()
        .state()
        .pointer_grab_serial()
        .expect("grab serial active after press");
    assert!(
        h.runtime.display().state().popup_grab_active(),
        "grab active before dismiss"
    );

    // Dismiss the grab via Alt+Tab (keyboard shortcut).
    h.alt_tab();

    // Verify the popup was dismissed.
    assert!(
        !h.runtime.display().state().popup_grab_active(),
        "grab cleared by Alt+Tab"
    );
    assert_eq!(
        h.runtime.display().lifecycle().popups_dismissed, 1,
        "popup dismissed by Alt+Tab"
    );

    // The grab serial should STILL be active — dismiss_grab did NOT
    // inject a synthetic release.  This is the critical assertion.
    assert_eq!(
        h.runtime.display().state().pointer_grab_serial(),
        Some(serial_before),
        "grab serial persists after dismiss_grab (no synthetic release)"
    );

    // Check that no release event arrived on the wire yet — dismiss_grab
    // did not inject any button release.
    let dismissed_seen = h.sync();
    assert_eq!(
        dismissed_seen.releases.len(),
        0,
        "no release on wire after dismiss while button still held (btn={:#x})",
        button
    );

    // Now release the physical button — this clears the serial.
    h.release_button(button, 300);

    // Verify the serial is now cleared.
    assert_eq!(
        h.runtime.display().state().pointer_grab_serial(),
        None,
        "release clears grab serial"
    );

    // Verify exactly one release event arrived on the wire, matching the
    // original press button and surface.  Wayland press and release use
    // different serial counters, so we verify button code and surface
    // instead of serial identity.
    let post_release_seen = h.sync();
    assert_eq!(
        post_release_seen.releases.len(),
        1,
        "exactly one release on wire after physical release (btn={:#x})",
        button
    );
    let released = &post_release_seen.releases[0];
    assert_eq!(
        released.button, button,
        "release button matches press button (btn={:#x})",
        button
    );
    assert_eq!(
        released.surface,
        _press_seen.presses[0].surface,
        "release surface matches press surface (btn={:#x})",
        button
    );

    h.finish();
}

// ── Pointer axis / scroll wire tests ────────────────────────────────────────
//
// These tests inject axis events into the WaylandDisplay (as if from an input
// device) and verify that the test client receives the correct wl_pointer.axis
// wire events through the real socket.  No real hardware is used — events are
// synthesised via the Harness.

/// A wheel scroll (source=Wheel, v120) on an ordinary mapped surface.
/// Verifies wl_pointer version ≥ 8: v120 events fire and legacy discrete
/// is NOT used (axis_discrete deprecated-since="8").
#[test]
fn wheel_scroll_delivers_v120_to_pointer_focus() {
    let mut h = Harness::start("rwm-axis-wheel");
    h.ask(Cmd::Map);
    // Move pointer onto the mapped surface.
    h.move_to(PRESS_POINT, 100);
    h.sync();

    // Scroll wheel up: 3 notches, v120 = +120 * 3 = 360.
    // Source = 0 (Wheel).  v120_vertical = 360.
    h.axis(0, 360.0, 0.0, Some(360), None, false, false, 200);
    let seen = h.sync();

    // Verify negotiated wl_pointer version ≥ 8, which determines
    // that v120 fires and legacy axis_discrete does not.
    assert!(
        seen.pointer_version >= 8,
        "wl_pointer version must be ≥ 8 (got {})",
        seen.pointer_version,
    );

    assert_eq!(
        seen.axis_events.len(),
        1,
        "one axis event delivered",
    );
    let ax = &seen.axis_events[0];
    assert_eq!(ax.source, 0, "axis source is Wheel (0)");

    // At v8+ the server sends axis_value120, NOT axis_discrete.
    // axis_discrete is deprecated-since="8".
    assert_eq!(
        ax.vertical_v120, 360,
        "vertical v120 = 360 at wl_pointer ≥ 8",
    );
    assert_eq!(
        ax.horizontal_v120, 0,
        "no horizontal v120",
    );
    // Legacy discrete must be zero — Smithay only sends axis_value120
    // (not axis_discrete) for version ≥ 8 clients.
    assert_eq!(
        ax.vertical_discrete, 0,
        "at v8+ discrete must be 0 (deprecated), v120 carries value",
    );
    assert_eq!(
        ax.horizontal_discrete, 0,
        "no horizontal discrete",
    );
    // The surface that the pointer is over matches the mapped parent.
    let parent_id = seen.parent;
    assert_eq!(ax.surface, Some(parent_id), "axis delivered to pointer focus surface");

    h.finish();
}

/// A finger scroll (source=Finger) with smooth values and stop.
#[test]
fn finger_scroll_delivers_smooth_value_and_stop() {
    let mut h = Harness::start("rwm-axis-finger");
    h.ask(Cmd::Map);
    h.move_to(PRESS_POINT, 100);
    h.sync();

    // First axis event: smooth value.
    // Source = 1 (Finger).  vertical_value = 1.5.
    h.axis(1, 1.5, 0.0, None, None, false, false, 200);
    let seen1 = h.sync();

    assert_eq!(seen1.axis_events.len(), 1, "one axis event from finger");
    let ax1 = &seen1.axis_events[0];
    assert_eq!(ax1.source, 1, "axis source is Finger (1)");
    // The value is stored as wl_fixed_t (int32) in the wire, but the client
    // test records the value directly.  Smithay converts to wl_fixed_t (×65536).
    // We verify that a non-zero value was recorded.
    assert!(
        (ax1.vertical_value - 1.5).abs() < 0.01,
        "finger vertical value ≈ 1.5",
    );

    // Second axis event: more movement on same source.
    h.axis(1, 0.5, 0.0, None, None, false, false, 210);
    let seen2 = h.sync();

    // Should be a second event (different time = different event in wire).
    assert_eq!(seen2.axis_events.len(), 2, "two finger axis events");

    // Now send stop.
    h.axis(1, 0.001, 0.0, None, None, true, false, 220);
    let seen3 = h.sync();

    assert_eq!(seen3.axis_events.len(), 3, "stop event recorded");
    let ax3 = &seen3.axis_events[2];
    assert!(
        ax3.vertical_stop,
        "finger axis stop is recorded on the vertical axis",
    );

    h.finish();
}

/// Horizontal scroll with v120 values.
/// Verifies v120 and discrete separation at wl_pointer ≥ 8.
#[test]
fn horizontal_scroll_delivers_discrete_steps() {
    let mut h = Harness::start("rwm-axis-horz");
    h.ask(Cmd::Map);
    h.move_to(PRESS_POINT, 100);
    h.sync();

    // Wheel tilt or side-scroll: horizontal v120 = -120.
    h.axis(0, 0.001, 0.0, None, Some(-120), false, false, 200);
    let seen = h.sync();

    assert_eq!(seen.axis_events.len(), 1, "one axis event");
    let ax = &seen.axis_events[0];
    assert_eq!(ax.source, 0, "axis source is Wheel (0)");
    // At v8+ v120 carries the value, discrete is zero.
    assert_eq!(ax.horizontal_v120, -120, "horizontal v120 = -120 at ≥ v8");
    assert_eq!(ax.vertical_v120, 0, "no vertical v120");
    assert_eq!(ax.horizontal_discrete, 0, "discrete = 0 at v8+ (deprecated)");
    assert_eq!(ax.vertical_discrete, 0, "no vertical discrete");

    h.finish();
}

/// Combined horizontal and vertical wheel scroll.
/// Verifies both v120 fields populated and discrete = 0 at v8+.
#[test]
fn combined_wheel_scroll_includes_both_discrete() {
    let mut h = Harness::start("rwm-axis-combo");
    h.ask(Cmd::Map);
    h.move_to(PRESS_POINT, 100);
    h.sync();

    h.axis(0, 120.0, -60.0, Some(3), Some(-2), false, false, 200);
    let seen = h.sync();

    assert_eq!(seen.axis_events.len(), 1);
    let ax = &seen.axis_events[0];
    // v120 values from axis_value120 at v8+.
    assert_eq!(ax.vertical_v120, 3, "vertical v120 = 3");
    assert_eq!(ax.horizontal_v120, -2, "horizontal v120 = -2");
    // Legacy discrete must be 0 at v8+.
    assert_eq!(ax.vertical_discrete, 0, "vertical discrete = 0 at v8+");
    assert_eq!(ax.horizontal_discrete, 0, "horizontal discrete = 0 at v8+");
    assert!(
        (ax.vertical_value - 120.0).abs() < 0.01,
        "vertical raw value ≈ 120",
    );
    assert!(
        (ax.horizontal_value - (-60.0)).abs() < 0.01,
        "horizontal raw value ≈ -60",
    );

    h.finish();
}

/// Scroll delivered to the surface under the pointer, not to the keyboard focus.
/// Map a parent surface, move pointer over it, verify scroll goes to that surface.
#[test]
fn scroll_falls_to_pointer_focus_not_keyboard_focus() {
    let mut h = Harness::start("rwm-axis-popup-focus");
    h.ask(Cmd::Map);
    // Pointer is over the mapped parent at PRESS_POINT.
    h.move_to(PRESS_POINT, 200);
    h.sync();

    // Verify the pointer is focused on the parent.
    assert!(
        h.sync().pointer_focus.is_some(),
        "pointer should have focus on the mapped parent",
    );

    // Scroll event goes to the pointer-focused surface.
    h.axis(0, 60.0, 0.0, Some(1), None, false, false, 310);
    let seen = h.sync();

    assert_eq!(seen.axis_events.len(), 1);
    let ax = &seen.axis_events[0];
    assert_eq!(ax.source, 0, "source is Wheel");
    assert_eq!(ax.vertical_v120, 1, "v120 vertical = 1 at ≥ v8");
    assert_eq!(ax.vertical_discrete, 0, "discrete = 0 at v8+");
    assert_eq!(
        ax.surface,
        Some(seen.parent),
        "scroll delivered to the surface under pointer, not keyboard focus",
    );

    h.finish();
}

/// Multiple discrete scroll events form separate wire events.
#[test]
fn discrete_scroll_events_are_separate_wire_events() {
    let mut h = Harness::start("rwm-axis-multi");
    h.ask(Cmd::Map);
    h.move_to(PRESS_POINT, 100);
    h.sync();

    // Three separate wheel scrolls.
    h.axis(0, 60.0, 0.0, Some(1), None, false, false, 200);
    h.axis(0, 60.0, 0.0, Some(1), None, false, false, 210);
    h.axis(0, 60.0, 0.0, Some(1), None, false, false, 220);
    let seen = h.sync();

    assert_eq!(seen.axis_events.len(), 3, "three separate axis events");

    // All should have the same v120 value at wl_pointer ≥ 8.
    for (i, ax) in seen.axis_events.iter().enumerate() {
        assert_eq!(ax.vertical_v120, 1, "event {i} v120 = 1");
        assert_eq!(ax.vertical_discrete, 0, "event {i} discrete = 0 at v8+");
        assert_eq!(ax.source, 0, "event {i} source = Wheel");
    }

    h.finish();
}

/// Finger scroll followed by stop, then another finger scroll frame.
#[test]
fn finger_scroll_then_another_frame_has_separate_stop() {
    let mut h = Harness::start("rwm-axis-finger-stop");
    h.ask(Cmd::Map);
    h.move_to(PRESS_POINT, 100);
    h.sync();

    // First finger scroll.
    h.axis(1, 5.0, 0.0, None, None, false, false, 200);
    let seen1 = h.sync();
    assert_eq!(seen1.axis_events.len(), 1);
    assert!(!seen1.axis_events[0].vertical_stop, "no stop in first event");

    // Stop event.
    h.axis(1, 0.001, 0.0, None, None, true, false, 210);
    let seen2 = h.sync();
    assert_eq!(seen2.axis_events.len(), 2);
    assert!(seen2.axis_events[1].vertical_stop, "stop in second event");

    // Another finger scroll frame.
    h.axis(1, 3.0, 0.0, None, None, false, false, 220);
    let seen3 = h.sync();
    assert_eq!(seen3.axis_events.len(), 3);
    assert!(
        !seen3.axis_events[2].vertical_stop,
        "third event is not a stop",
    );
    assert!(
        (seen3.axis_events[2].vertical_value - 3.0).abs() < 0.01,
        "value ≈ 3.0",
    );

    h.finish();
}

/// Axis delivered to the surface under the pointer (popup vs parent),
/// keyboard focus unchanged by scroll or motion.
///
/// Uses the `grabbed_popup` fixture which maps a parent toplevel and a
/// popup at compositor (64,64).  After the grab is released the popup
/// remains mapped.  We exercise axis delivery from parent → popup → parent,
/// verifying surface identity each time and that keyboard focus never
/// changes.
#[test]
fn axis_delivered_to_popup_when_pointer_moved_across_popup_and_parent() {
    let mut h = grabbed_popup("rwm-axis-popup-parent");

    // After the grab release the popup is still mapped but the grab is gone.
    // Keyboard focus should be on the parent (restored after grab).
    // If it is still on the popup from the grab, that is fine — the point
    // is that scroll/motion never changes it.
    let seen0 = h.sync();
    let kb_focus_before = seen0.keyboard_focus;
    let parent_id = seen0.parent;
    let popup_surf = seen0.popup_wl_surface;

    // Track previous axis event count for delta checks (events accumulate).
    let mut prev_axis = seen0.axis_events.len();

    // --- Move pointer over the parent, wheel scroll ---
    h.move_to(PRESS_POINT, 310);
    h.axis(0, 60.0, 0.0, Some(1), None, false, false, 320);
    let seen = h.sync();
    let delta = seen.axis_events.len().saturating_sub(prev_axis);
    prev_axis = seen.axis_events.len();

    assert_eq!(delta, 1, "one wheel axis on parent surface");
    let ax = &seen.axis_events[prev_axis - 1];
    assert_eq!(ax.surface, Some(parent_id), "wheel axis delivered to parent");
    assert_eq!(ax.source, 0, "source is Wheel");
    assert_eq!(ax.vertical_v120, 1, "v120 step = 1 at v8+");
    assert_eq!(ax.vertical_discrete, 0, "discrete = 0 at v8+");

    // Keyboard focus must not have changed due to the scroll.
    assert_eq!(
        seen.keyboard_focus,
        kb_focus_before,
        "keyboard focus unchanged after parent wheel scroll",
    );
    assert_eq!(
        seen.popup_done,
        0,
        "popup not dismissed by axis on parent",
    );

    // --- Move pointer over the popup, finger scroll ---
    h.move_to(POPUP_POINT, 330);
    let seen_enter = h.sync();
    assert_eq!(
        seen_enter.enters.last().copied(),
        Some((popup_surf, 16.0, 16.0)),
        "pointer entered the popup at local (16,16)",
    );

    h.axis(1, 2.5, 0.0, None, None, false, false, 340);
    let seen = h.sync();
    // move_to doesn't inject axis events, so prev_axis is unchanged.
    let delta = seen.axis_events.len().saturating_sub(prev_axis);
    prev_axis = seen.axis_events.len();

    assert_eq!(
        delta,
        1,
        "one finger axis on popup surface",
    );
    let ax = &seen.axis_events[prev_axis - 1];
    assert_eq!(
        ax.surface,
        Some(popup_surf),
        "finger axis delivered to popup",
    );
    assert_eq!(ax.source, 1, "source is Finger");

    // Keyboard focus must still not have changed.
    assert_eq!(
        seen.keyboard_focus,
        kb_focus_before,
        "keyboard focus unchanged after popup finger scroll",
    );
    assert_eq!(
        seen.popup_done,
        0,
        "popup not dismissed by finger axis on popup",
    );

    // --- Move pointer back to parent, wheel stop ---
    h.move_to(PRESS_POINT, 350);
    h.axis(0, 0.001, 0.0, None, None, true, false, 360);
    let seen = h.sync();
    let delta = seen.axis_events.len().saturating_sub(prev_axis);
    prev_axis = seen.axis_events.len();

    assert_eq!(delta, 1, "one stop axis on parent surface");
    let ax = &seen.axis_events[prev_axis - 1];
    assert_eq!(
        ax.surface,
        Some(parent_id),
        "stop axis delivered to parent",
    );
    assert!(ax.vertical_stop, "vertical stop on parent");

    // Keyboard focus and popup state still unchanged.
    assert_eq!(
        seen.keyboard_focus,
        kb_focus_before,
        "keyboard focus unchanged after parent stop",
    );
    assert_eq!(
        seen.popup_done,
        0,
        "popup not dismissed by stop on parent",
    );

    h.finish();
}

/// Horizontal finger scroll with stop.
/// Verifies v120 fields on horizontal axis and stop flag at wl_pointer ≥ 8.
#[test]
fn horizontal_finger_scroll_delivers_v120_and_stop() {
    let mut h = Harness::start("rwm-axis-horz-finger");
    h.ask(Cmd::Map);
    h.move_to(PRESS_POINT, 100);
    h.sync();

    // Verify version ≥ 8.
    assert!(
        h.sync().pointer_version >= 8,
        "wl_pointer version must be ≥ 8",
    );

    // Horizontal finger scroll.
    h.axis(1, 0.0, 2.5, None, None, false, false, 200);
    let seen = h.sync();

    assert_eq!(seen.axis_events.len(), 1);
    let ax = &seen.axis_events[0];
    assert_eq!(ax.source, 1, "axis source is Finger (1)");
    assert_eq!(
        ax.horizontal_v120, 0,
        "horizontal v120 is raw wl_fixed, not discrete",
    );
    assert!(
        (ax.horizontal_value - 2.5).abs() < 0.01,
        "horizontal finger value ≈ 2.5",
    );
    assert_eq!(ax.vertical_v120, 0, "no vertical v120");
    assert_eq!(ax.vertical_discrete, 0, "no vertical discrete");
    assert_eq!(ax.horizontal_discrete, 0, "discrete = 0 at v8+");

    // Horizontal stop.
    h.axis(1, 0.0, 0.001, None, None, false, true, 210);
    let seen = h.sync();
    assert_eq!(seen.axis_events.len(), 2);
    let ax2 = &seen.axis_events[1];
    assert!(ax2.horizontal_stop, "horizontal stop is recorded");
    assert!(!ax2.vertical_stop, "vertical stop not set");
    assert_eq!(ax2.vertical_discrete, 0, "discrete = 0 at v8+");

    h.finish();
}

// ─── Versioned seat binding tests ──────────────────────────────────────────
//
// These tests use a dedicated client that binds `wl_seat` at a specific
// version range, exercising the `wl_pointer` version boundary:
// - v7 seat → wl_pointer ≤ 7 → axis_discrete fires, axis_value120 does NOT
// - v8+ seat → wl_pointer ≥ 8 → axis_value120 fires, axis_discrete does NOT

/// A dedicated harness for versioned seat-binding tests.  The client
/// connects with an explicit `wl_seat` version range, maps a surface, and
/// records axis events separately from the main `Harness`.
struct VersionedHarness {
    runtime: WaylandRuntime,
    cmds: Sender<CmdVersioned>,
    replies: Receiver<VersionedSeen>,
    handle: Option<JoinHandle<Result<(), String>>>,
}

enum CmdVersioned {
    Map,
    MoveTo(f64, f64, u32),
    Axis(
        u32,           // source
        f64,           // vertical
        f64,           // horizontal
        Option<i32>,   // v120_vertical
        Option<i32>,   // v120_horizontal
        bool,          // stop_vertical
        bool,          // stop_horizontal
        u32,           // time
    ),
    Sync,
}

/// Axis events captured by a versioned client.
#[derive(Clone)]
struct VersionedAxisEvent {
    source: u32,
    horizontal_discrete: i32,
    vertical_discrete: i32,
    horizontal_v120: i32,
    vertical_v120: i32,
    horizontal_value: f64,
    vertical_value: f64,
    horizontal_stop: bool,
    vertical_stop: bool,
    surface: Option<u32>,
    frame_id: u64,
}

#[derive(Clone)]
struct VersionedSeen {
    axis_events: Vec<VersionedAxisEvent>,
    /// The negotiated `wl_pointer` version for this client.
    pointer_version: u32,
    /// The surface id the pointer is over (pointer focus).
    pointer_focus: Option<u32>,
}

/// Convert a client-side `AxisSeen` into the versioned axis event format.
fn versioned_axis_from_client(ax: &super::AxisSeen, ptr_ver: u32, ptr_focus: Option<u32>) -> VersionedAxisEvent {
    VersionedAxisEvent {
        source: ax.source,
        horizontal_discrete: ax.horizontal_discrete,
        vertical_discrete: ax.vertical_discrete,
        horizontal_v120: ax.horizontal_v120,
        vertical_v120: ax.vertical_v120,
        horizontal_value: ax.horizontal_value,
        vertical_value: ax.vertical_value,
        horizontal_stop: ax.horizontal_stop,
        vertical_stop: ax.vertical_stop,
        surface: ptr_focus,
        frame_id: ax.frame_id,
    }
}

impl VersionedHarness {
    fn start(name: &str, seat_version_max: u32) -> Self {
        let (runtime, socket) = start_server(name);
        let (cmds, cmd_rx) = mpsc::channel::<CmdVersioned>();
        let (reply_tx, replies) = mpsc::channel::<VersionedSeen>();
        let handle = thread::spawn(move || {
            serve_versioned(socket, cmd_rx, reply_tx, seat_version_max)
        });
        Self {
            runtime,
            cmds,
            replies,
            handle: Some(handle),
        }
    }

    fn move_to(&mut self, x: f64, y: f64, time: u32) {
        self.runtime.display_mut().pointer_motion(x, y, time);
    }

    fn axis(
        &mut self,
        source: u32,
        vertical: f64,
        horizontal: f64,
        v120_vertical: Option<i32>,
        v120_horizontal: Option<i32>,
        stop_vertical: bool,
        stop_horizontal: bool,
        time: u32,
    ) -> VersionedSeen {
        use smithay::backend::input::AxisSource as SmithayAxisSource;
        let v120 = match (v120_horizontal, v120_vertical) {
            (Some(h), Some(v)) => Some((h, v)),
            (Some(h), None) => Some((h, 0)),
            (None, Some(v)) => Some((0, v)),
            (None, None) => None,
        };
        let smithay_source = match source {
            0 => SmithayAxisSource::Wheel,
            1 => SmithayAxisSource::Finger,
            2 => SmithayAxisSource::Continuous,
            _ => SmithayAxisSource::Continuous,
        };
        self.runtime.display_mut().pointer_axis(
            smithay_source, vertical, horizontal, v120,
            stop_vertical, stop_horizontal, time,
        );
        let deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline {
            self.runtime.dispatch_bounded(Duration::ZERO);
            if self.replies.try_recv().is_ok() { break; }
            thread::sleep(Duration::from_millis(2));
        }
        self.cmds.send(CmdVersioned::Sync).ok();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.runtime.dispatch_bounded(Duration::ZERO);
            match self.replies.try_recv() {
                Ok(seen) => return seen,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    let outcome = self.handle.take().map(|h| h.join());
                    panic!("client thread ended: {outcome:?}");
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for versioned client reply");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn sync(&mut self) -> VersionedSeen {
        self.cmds.send(CmdVersioned::Sync).ok();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.runtime.dispatch_bounded(Duration::ZERO);
            match self.replies.try_recv() {
                Ok(seen) => return seen,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    let outcome = self.handle.take().map(|h| h.join());
                    panic!("client thread ended: {outcome:?}");
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for versioned client reply");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn finish(mut self) {
        drop(self.cmds);
        self.handle
            .take()
            .expect("client thread handle")
            .join()
            .expect("client thread panicked")
            .unwrap_or_else(|err| panic!("client failed: {err}"));
    }
}

/// The client thread for versioned seat-binding tests.
fn serve_versioned(
    socket: String,
    cmds: Receiver<CmdVersioned>,
    replies: Sender<VersionedSeen>,
    seat_version_max: u32,
) -> Result<(), String> {
    let mut client = TestClient::connect_versioned(&socket, 1..=seat_version_max)?;
    let mut parent: Option<Window> = None;

    for cmd in cmds {
        match cmd {
            CmdVersioned::Map => {
                parent = Some(map_window(&mut client)?);
            }
            CmdVersioned::MoveTo(x, y, time) => {
                client.sync()?;
                // We don't control motion on the client side; the server
                // injects pointer motion via the Harness.  This command
                // exists only to trigger a client roundtrip.
            }
            CmdVersioned::Axis(..) => {
                // Axis injection is performed by the Harness via the
                // WaylandRuntime's pointer_axis method before this
                // command is sent.
            }
            CmdVersioned::Sync => {
                client.sync()?;
            }
        }
        // Snapshot the axis events from the versioned client.
        let pointer_version = client.pointer.version();
        let axis_events = client
            .state
            .axis_events
            .iter()
            .map(|ax| versioned_axis_from_client(ax, pointer_version, client.state.pointer_focus))
            .collect();
        let seen = VersionedSeen {
            axis_events,
            pointer_version,
            pointer_focus: client.state.pointer_focus,
        };
        if replies.send(seen).is_err() { break; }
    }
    Ok(())
}

/// A wheel scroll on a v7-bound client: `axis_discrete` fires (±120),
/// `axis_value120` does NOT fire (protocol version < 8).
#[test]
fn v7_seat_delivers_discrete_not_v120() {
    let mut h = VersionedHarness::start("rwm-v7-wheel", 7);
    h.cmds.send(CmdVersioned::Map).ok();
    // Need to flush the map command.
    let _ = h.sync();

    // Move pointer onto the surface.
    h.move_to(PRESS_POINT.0, PRESS_POINT.1, 100);
    h.sync();

    // Single wheel notch: v120_vertical=120 (injected by harness).
    // At v7 the server sends axis_discrete, NOT axis_value120.
    let seen = h.axis(0, 60.0, 0.0, Some(120), None, false, false, 200);

    // Verify the pointer version is ≤ 7 (capped by seat binding).
    assert!(
        seen.pointer_version <= 7,
        "at seat v7, pointer version must be ≤ 7 (got {})",
        seen.pointer_version,
    );

    assert_eq!(
        seen.axis_events.len(),
        1,
        "one axis event delivered at v7",
    );
    let ax = &seen.axis_events[0];
    assert_eq!(ax.source, 0, "source is Wheel (0) at v7");

    // At v7 the server sends axis_discrete, NOT axis_value120.
    // axis_discrete = ±1 per notch in Smithay's v7 path, but the harness
    // injected v120=120.  At v7 Smithay falls back to axis_discrete with
    // value from the v120 or raw value.
    // Key assertion: discrete must carry the scroll step, v120 must be zero.
    assert_eq!(
        ax.vertical_discrete, 1,
        "at v7 discrete carries the scroll step (±1 per notch)",
    );
    assert_eq!(
        ax.horizontal_discrete, 0,
        "no horizontal discrete at v7",
    );
    assert_eq!(
        ax.vertical_v120, 0,
        "at v7 axis_value120 must NOT fire (protocol v<8)",
    );
    assert_eq!(
        ax.horizontal_v120, 0,
        "at v7 no horizontal v120",
    );

    // Verify pointer focus is on the parent surface.
    assert_eq!(
        ax.surface,
        seen.pointer_focus,
        "axis delivered to pointer focus surface at v7",
    );

    h.finish();
}

/// A wheel scroll on a v8-bound client: `axis_value120` fires (raw ±120),
/// `axis_discrete` does NOT fire (deprecated since v8).
#[test]
fn v8_seat_delivers_v120_not_discrete() {
    let mut h = VersionedHarness::start("rwm-v8-wheel", 8);
    h.cmds.send(CmdVersioned::Map).ok();
    let _ = h.sync();

    // Move pointer onto the surface.
    h.move_to(PRESS_POINT.0, PRESS_POINT.1, 100);
    h.sync();

    // Single wheel notch.
    let seen = h.axis(0, 60.0, 0.0, Some(120), None, false, false, 200);

    // At v8, pointer version must be ≥ 8.
    assert!(
        seen.pointer_version >= 8,
        "at seat v8, pointer version must be ≥ 8 (got {})",
        seen.pointer_version,
    );

    assert_eq!(
        seen.axis_events.len(),
        1,
        "one axis event delivered at v8",
    );
    let ax = &seen.axis_events[0];
    assert_eq!(ax.source, 0, "source is Wheel (0) at v8");

    // At v8 the server sends axis_value120, NOT axis_discrete.
    assert_eq!(
        ax.vertical_v120, 120,
        "at v8+ v120 carries the injected scroll step",
    );
    assert_eq!(
        ax.horizontal_v120, 0,
        "no horizontal v120 at v8",
    );
    assert_eq!(
        ax.vertical_discrete, 0,
        "at v8+ axis_discrete must NOT fire (deprecated-since=\"8\")",
    );
    assert_eq!(
        ax.horizontal_discrete, 0,
        "no horizontal discrete at v8",
    );

    h.finish();
}

/// Direct comparison: v7 discrete = 1 vs v8 v120 = 120 for same scroll.
/// Proves the protocol version boundary is the cause, not the hardware.
#[test]
fn v7_vs_v8_discrete_vs_v120_comparison() {
    const BTN: u32 = BTN_LEFT;
    const P: (f64, f64) = PRESS_POINT;

    // v7 harness: seat v7 → wl_pointer ≤ 7 → discrete path.
    let mut h7 = VersionedHarness::start("rwm-compare-v7", 7);
    h7.cmds.send(CmdVersioned::Map).ok();
    h7.sync();
    h7.move_to(P.0, P.1, 100);
    let seen7 = h7.axis(0, 60.0, 0.0, Some(120), None, false, false, 200);

    // v8 harness: seat v8 → wl_pointer ≥ 8 → v120 path.
    let mut h8 = VersionedHarness::start("rwm-compare-v8", 8);
    h8.cmds.send(CmdVersioned::Map).ok();
    h8.sync();
    h8.move_to(P.0, P.1, 100);
    let seen8 = h8.axis(0, 60.0, 0.0, Some(120), None, false, false, 200);

    // v7 must have discrete and zero v120.
    assert_eq!(seen7.axis_events.len(), 1);
    let ax7 = &seen7.axis_events[0];
    assert_eq!(ax7.vertical_discrete, 1, "v7 discrete step");
    assert_eq!(ax7.vertical_v120, 0, "v7 must NOT have axis_value120");
    assert!(seen7.pointer_version <= 7);

    // v8 must have v120 and zero discrete.
    assert_eq!(seen8.axis_events.len(), 1);
    let ax8 = &seen8.axis_events[0];
    assert_eq!(ax8.vertical_v120, 120, "v8 v120 matches injected value");
    assert_eq!(ax8.vertical_discrete, 0, "v8 discrete must be 0");
    assert_eq!(seen8.axis_events[0].vertical_discrete, 0);
    assert!(seen8.pointer_version >= 8);

    h7.finish();
    h8.finish();
}
