//! Fullscreen and Super+F over the private Wayland protocol.
//!
//! The client runs its script on its own thread and pauses at checkpoints,
//! reporting the toplevel views it observed.  The test thread pumps the
//! server, injects input while the client is paused, then resumes the client.

use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct View {
    size: (i32, i32),
    activated: bool,
    fullscreen: bool,
}

const HALF: (i32, i32) = (960, 1080);
const FULL: (i32, i32) = (1920, 1080);
const HALF_IDLE: View = View { size: HALF, activated: false, fullscreen: false };
const HALF_ACTIVE: View = View { size: HALF, activated: true, fullscreen: false };
const FULL_IDLE_FS: View = View { size: FULL, activated: false, fullscreen: true };
const FULL_ACTIVE_FS: View = View { size: FULL, activated: true, fullscreen: true };

const KEY_F: u32 = 33;
const KEY_B: u32 = 48;
const KEY_LEFT_CTRL: u32 = 29;
const KEY_LEFT_META: u32 = 125;

enum Msg {
    Pause(Vec<View>),
    Failed(String),
}

/// Client side of the checkpoint handshake.
struct Gate {
    tx: Sender<Msg>,
    go: Receiver<()>,
}

impl Gate {
    /// Reports `views` to the test thread and blocks until it resumes us.
    fn pause(&self, views: Vec<View>) -> Result<(), String> {
        self.tx.send(Msg::Pause(views)).map_err(|err| err.to_string())?;
        self.go.recv().map_err(|_| "test thread went away".to_string())
    }
}

/// Test side of the checkpoint handshake.
struct Harness {
    rx: Receiver<Msg>,
    go: Sender<()>,
}

impl Harness {
    /// Pumps the server until the client pauses, then returns its views.
    fn wait_pause(&self, runtime: &mut WaylandRuntime, what: &str) -> Vec<View> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            for _ in 0..50 {
                let _ = runtime.dispatch_bounded(Duration::ZERO);
            }
            match self.rx.try_recv() {
                Ok(Msg::Pause(views)) => return views,
                Ok(Msg::Failed(err)) => panic!("client failed while waiting for {what}: {err}"),
                Err(TryRecvError::Disconnected) => panic!("client exited while waiting for {what}"),
                Err(TryRecvError::Empty) => {}
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn resume(&self) {
        self.go.send(()).expect("client is paused");
    }
}

fn spawn_client<F>(path: String, log: KeyboardLog, script: F) -> Harness
where
    F: FnOnce(String, Gate, KeyboardLog) -> Result<(), String> + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    let (go, go_rx) = mpsc::channel();
    let gate = Gate { tx: tx.clone(), go: go_rx };
    thread::spawn(move || {
        if let Err(err) = script(path, gate, log) {
            let _ = tx.send(Msg::Failed(err));
        }
    });
    Harness { rx, go }
}

/// Presses `keys` in order, then releases them in reverse order.
fn chord(runtime: &mut WaylandRuntime, keys: &[u32], time: u32) {
    for (i, key) in keys.iter().enumerate() {
        runtime.display_mut().evdev_key_input(*key, true, time + i as u32);
    }
    for (i, key) in keys.iter().rev().enumerate() {
        runtime.display_mut().evdev_key_input(*key, false, time + 100 + i as u32);
    }
}

fn view(client: &TestClient, win: &Window) -> Result<View, String> {
    let seen = toplevel_seen(client, win)?;
    Ok(View {
        size: seen.size,
        activated: seen.activated,
        fullscreen: client
            .state
            .toplevel_fullscreen
            .get(&win.top.id().protocol_id())
            .copied()
            .unwrap_or(false),
    })
}

/// Syncs until `win` shows a view satisfying `done`, failing after a deadline.
fn wait_view(
    client: &mut TestClient,
    win: &Window,
    what: &str,
    done: impl Fn(&View) -> bool,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        client.sync()?;
        if view(client, win).is_ok_and(|v| done(&v)) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for {what}"));
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Syncs until the recorded keyboard events satisfy `done`.
fn wait_keys(
    client: &mut TestClient,
    log: &KeyboardLog,
    what: &str,
    done: impl Fn(&[KeyboardWire]) -> bool,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        client.sync()?;
        if done(&log.lock().unwrap().events) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for {what}"));
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Maps two toplevels, A then B, with B focused and both acknowledged.
fn map_pair(client: &mut TestClient) -> Result<(Window, Window), String> {
    let a = client.create_window()?;
    client.ack_latest(&a.xdg)?;
    client.attach_buffer(&a.surface)?;
    let b = client.create_window()?;
    client.ack_latest(&b.xdg)?;
    client.attach_buffer(&b.surface)?;
    client.ack_latest(&a.xdg)?;
    client.sync()?;
    Ok((a, b))
}

fn new_display(name: &str) -> (WaylandRuntime, String) {
    let display = WaylandDisplay::new(Some(name.into())).expect("WaylandDisplay::new");
    let path = display
        .socket_path()
        .expect("socket_path")
        .to_string_lossy()
        .into_owned();
    (WaylandRuntime::new(display).expect("WaylandRuntime::new"), path)
}

/// Super+F enters fullscreen on the focused toplevel at the full output size,
/// leaves the other tile alone, and exit restores the tiled layout.  The
/// Super+F keystroke must not reach the client; Super itself is forwarded.
#[test]
fn test_super_f_toggles_fullscreen_and_restores_tiles() {
    let (mut runtime, path) = new_display("rwm-fs-toggle");
    let log: KeyboardLog = Arc::default();
    let harness = spawn_client(path, log.clone(), |path, gate, log| {
        let mut client = TestClient::connect_with_keyboard(&path, Some(log.clone()))?;
        let (a, b) = map_pair(&mut client)?;
        wait_view(&mut client, &b, "b tiled", |v| *v == HALF_ACTIVE)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;

        wait_view(&mut client, &b, "b fullscreen", |v| *v == FULL_ACTIVE_FS)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;

        wait_view(&mut client, &b, "b restored", |v| *v == HALF_ACTIVE)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;
        Ok(())
    });

    let tiled = harness.wait_pause(&mut runtime, "tiled windows");
    assert_eq!(tiled, vec![HALF_IDLE, HALF_ACTIVE]);
    assert!(runtime.display().state().fullscreen_leaf().is_none());
    chord(&mut runtime, &[KEY_LEFT_META, KEY_F], 300);
    harness.resume();

    let on = harness.wait_pause(&mut runtime, "fullscreen");
    assert_eq!(on, vec![HALF_IDLE, FULL_ACTIVE_FS], "other tile must keep its size");
    assert_eq!(runtime.display().state().fullscreen_leaf(), runtime.display().state().focused_leaf());
    chord(&mut runtime, &[KEY_LEFT_META, KEY_F], 400);
    harness.resume();

    let off = harness.wait_pause(&mut runtime, "restored");
    assert_eq!(off, vec![HALF_IDLE, HALF_ACTIVE]);
    assert!(runtime.display().state().fullscreen_leaf().is_none());
    harness.resume();

    let events = log.lock().unwrap().events.clone();
    assert!(
        events.iter().all(|e| !matches!(e, KeyboardWire::Key { key, .. } if *key == KEY_F)),
        "Super+F must not leak F to the client: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, KeyboardWire::Key { key, pressed: true, .. } if *key == KEY_LEFT_META)),
        "Super must still be forwarded: {events:?}"
    );
}

/// Client-initiated set_fullscreen and unset_fullscreen on a toplevel that is
/// not focused go through the same transition and restore its tile.
#[test]
fn test_client_fullscreen_request_and_unset() {
    let (mut runtime, path) = new_display("rwm-fs-request");
    let harness = spawn_client(path, Arc::default(), |path, gate, _log| {
        let mut client = TestClient::connect(&path)?;
        let (a, b) = map_pair(&mut client)?;
        wait_view(&mut client, &b, "b tiled", |v| *v == HALF_ACTIVE)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;

        a.top.set_fullscreen(None);
        wait_view(&mut client, &a, "a fullscreen", |v| *v == FULL_IDLE_FS)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;

        a.top.unset_fullscreen();
        wait_view(&mut client, &a, "a restored", |v| *v == HALF_IDLE)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;
        Ok(())
    });

    assert_eq!(harness.wait_pause(&mut runtime, "tiled"), vec![HALF_IDLE, HALF_ACTIVE]);
    harness.resume();

    let on = harness.wait_pause(&mut runtime, "client fullscreen");
    assert_eq!(on, vec![FULL_IDLE_FS, HALF_ACTIVE]);
    let state = runtime.display().state();
    assert!(state.fullscreen_leaf().is_some());
    assert_ne!(state.fullscreen_leaf(), state.focused_leaf());
    harness.resume();

    assert_eq!(harness.wait_pause(&mut runtime, "client unset"), vec![HALF_IDLE, HALF_ACTIVE]);
    assert!(runtime.display().state().fullscreen_leaf().is_none());
    harness.resume();
}

/// Unmapping the fullscreen toplevel clears the fullscreen slot.  Remapping it
/// gives it its tiled size back, with no stale fullscreen state.
#[test]
fn test_fullscreen_cleared_on_unmap() {
    let (mut runtime, path) = new_display("rwm-fs-unmap");
    let log: KeyboardLog = Arc::default();
    let harness = spawn_client(path, log.clone(), |path, gate, log| {
        let mut client = TestClient::connect_with_keyboard(&path, Some(log))?;
        let (a, b) = map_pair(&mut client)?;
        wait_view(&mut client, &b, "b tiled", |v| *v == HALF_ACTIVE)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;

        wait_view(&mut client, &b, "b fullscreen", |v| *v == FULL_ACTIVE_FS)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;

        client.detach_buffer(&b.surface)?;
        wait_view(&mut client, &a, "a alone", |v| v.size == FULL)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;

        client.ack_latest(&b.xdg)?;
        client.attach_buffer(&b.surface)?;
        wait_view(&mut client, &b, "b remapped tiled", |v| *v == HALF_ACTIVE)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;
        Ok(())
    });

    harness.wait_pause(&mut runtime, "tiled");
    chord(&mut runtime, &[KEY_LEFT_META, KEY_F], 300);
    harness.resume();

    let on = harness.wait_pause(&mut runtime, "fullscreen");
    assert_eq!(on[1], FULL_ACTIVE_FS);
    assert!(runtime.display().state().fullscreen_leaf().is_some());
    harness.resume();

    let unmapped = harness.wait_pause(&mut runtime, "unmapped");
    assert_eq!(unmapped[0].size, FULL);
    assert!(
        runtime.display().state().fullscreen_leaf().is_none(),
        "unmap must clear the fullscreen slot"
    );
    harness.resume();

    let remapped = harness.wait_pause(&mut runtime, "remapped");
    assert_eq!(remapped, vec![HALF_IDLE, HALF_ACTIVE]);
    assert!(runtime.display().state().fullscreen_leaf().is_none());
    harness.resume();
}

/// While a toplevel is fullscreen, pointer hit-testing over the whole output
/// lands on that toplevel's surface, not on the tile underneath.
#[test]
fn test_pointer_over_fullscreen_hits_fullscreen_leaf() {
    let (mut runtime, path) = new_display("rwm-fs-pointer");
    let harness = spawn_client(path, Arc::default(), |path, gate, _log| {
        let mut client = TestClient::connect(&path)?;
        let (a, b) = map_pair(&mut client)?;
        wait_view(&mut client, &b, "b tiled", |v| *v == HALF_ACTIVE)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;

        wait_view(&mut client, &b, "b fullscreen", |v| *v == FULL_ACTIVE_FS)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;
        Ok(())
    });

    harness.wait_pause(&mut runtime, "tiled");
    runtime.display_mut().pointer_motion(100.0, 100.0, 100);
    let focused = runtime.display().state().focused_leaf();
    assert!(
        runtime.display().state().pointer_focus_leaf().is_some_and(|leaf| Some(leaf) != focused),
        "pointer over the left tile should hit the other toplevel before fullscreen"
    );

    chord(&mut runtime, &[KEY_LEFT_META, KEY_F], 300);
    harness.resume();
    harness.wait_pause(&mut runtime, "fullscreen");

    let focused = runtime.display().state().focused_leaf();
    for (x, y, time) in [(100.0, 100.0, 200), (1500.0, 500.0, 201)] {
        runtime.display_mut().pointer_motion(x, y, time);
        assert_eq!(
            runtime.display().state().pointer_focus_leaf(),
            focused,
            "pointer at ({x}, {y}) must hit the fullscreen toplevel"
        );
    }
    harness.resume();
}

/// Super+Ctrl+B is not a supported Wayland action, so the whole chord is
/// forwarded to the focused client and the fullscreen state is untouched.
#[test]
fn test_unsupported_binding_is_forwarded() {
    let (mut runtime, path) = new_display("rwm-fs-forward");
    let log: KeyboardLog = Arc::default();
    let harness = spawn_client(path, log.clone(), |path, gate, log| {
        let mut client = TestClient::connect_with_keyboard(&path, Some(log.clone()))?;
        let (a, b) = map_pair(&mut client)?;
        wait_view(&mut client, &b, "b tiled", |v| *v == HALF_ACTIVE)?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;

        wait_keys(&mut client, &log, "forwarded ToggleBar chord", |events| {
            events.iter().any(|e| matches!(e, KeyboardWire::Key { key: KEY_B, pressed: false, .. }))
        })?;
        gate.pause(vec![view(&client, &a)?, view(&client, &b)?])?;
        Ok(())
    });

    harness.wait_pause(&mut runtime, "tiled");
    chord(&mut runtime, &[KEY_LEFT_META, KEY_LEFT_CTRL, KEY_B], 500);
    harness.resume();

    let after = harness.wait_pause(&mut runtime, "forwarded chord");
    assert_eq!(after, vec![HALF_IDLE, HALF_ACTIVE]);
    assert!(runtime.display().state().fullscreen_leaf().is_none());
    let events = log.lock().unwrap().events.clone();
    for key in [KEY_LEFT_META, KEY_LEFT_CTRL, KEY_B] {
        assert!(
            events.iter().any(|e| matches!(e, KeyboardWire::Key { key: k, pressed: true, surface: Some(_) } if *k == key)),
            "key {key} must be forwarded on press: {events:?}"
        );
    }
    harness.resume();
}
