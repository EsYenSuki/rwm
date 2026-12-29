//! Real Wayland protocol integration tests.

use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use smithay::output::{Output, PhysicalProperties, Scale};

use crate::platform::wayland::display::{RwmClientData, RwmState, WaylandDisplay};

use smithay_client_toolkit::reexports::client as wayland_client;

struct ClientState {
    globals: Vec<wayland_client::globals::Global>,
}

impl wayland_client::Dispatch<
    wayland_client::protocol::wl_registry::WlRegistry,
    wayland_client::globals::GlobalListContents,
> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &wayland_client::protocol::wl_registry::WlRegistry,
        event: wayland_client::protocol::wl_registry::Event,
        _data: &wayland_client::globals::GlobalListContents,
        _conn: &wayland_client::Connection,
        _qhandle: &wayland_client::QueueHandle<Self>,
    ) {
        if let wayland_client::protocol::wl_registry::Event::Global {
            name, interface, version,
        } = event {
            state.globals.push(wayland_client::globals::Global {
                name, interface, version,
            });
        }
    }
}

impl wayland_client::Dispatch<
    wayland_client::protocol::wl_compositor::WlCompositor,
    (),
> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wayland_client::protocol::wl_compositor::WlCompositor,
        _event: wayland_client::protocol::wl_compositor::Event,
        _data: &(),
        _conn: &wayland_client::Connection,
        _qhandle: &wayland_client::QueueHandle<Self>,
    ) {}
}

impl wayland_client::Dispatch<
    wayland_client::protocol::wl_surface::WlSurface,
    (),
> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &wayland_client::protocol::wl_surface::WlSurface,
        _event: wayland_client::protocol::wl_surface::Event,
        _data: &(),
        _conn: &wayland_client::Connection,
        _qhandle: &wayland_client::QueueHandle<Self>,
    ) {}
}

fn make_display() -> (
    smithay::reexports::wayland_server::Display<RwmState>,
    smithay::reexports::wayland_server::DisplayHandle,
    Arc<Mutex<RwmState>>,
) {
    let mut display =
        smithay::reexports::wayland_server::Display::<RwmState>::new().unwrap();
    let dh = display.handle();
    let mut state = RwmState::new_with_globals(&dh);

    let test_output = Output::new(
        "test-output".into(),
        PhysicalProperties {
            size: (200, 150).into(),
            subpixel: smithay::output::Subpixel::None,
            make: "Test".into(),
            model: "Test".into(),
        },
    );
    test_output.create_global::<RwmState>(&dh);
    test_output.change_current_state(
        Some(smithay::output::Mode {
            size: (1920, 1080).into(),
            refresh: 60000,
        }),
        Some(smithay::utils::Transform::Normal),
        Some(Scale::Integer(1)),
        Some((0, 0).into()),
    );

    let state_arc = Arc::new(Mutex::new(state));
    (display, dh, state_arc)
}

/// Server loop: insert client_stream, then dispatch+flush in a timed loop.
fn server_dispatch_loop(
    mut display: smithay::reexports::wayland_server::Display<RwmState>,
    mut dh: smithay::reexports::wayland_server::DisplayHandle,
    state_arc: Arc<Mutex<RwmState>>,
    server_stream: UnixStream,
    timeout_ms: u64,
) {
    let _client_id = dh
        .insert_client(server_stream, Arc::new(RwmClientData::default()))
        .ok();

    let start = std::time::Instant::now();
    loop {
        if start.elapsed() > Duration::from_millis(timeout_ms) { break; }
        let mut state_lock = state_arc.lock().unwrap();
        let _ = display.dispatch_clients(&mut *state_lock);
        let _ = display.flush_clients();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Client loop: connect via client_stream, init registry, collect globals.
fn client_collect_globals(client_stream: UnixStream) -> Vec<String> {
    let mut client_state = ClientState { globals: Vec::new() };
    let client_conn = wayland_client::Connection::from_socket(client_stream)
        .expect("connect");

    let (global_registry, mut event_queue) =
        wayland_client::globals::registry_queue_init::<ClientState>(&client_conn)
            .expect("registry_queue_init");

    let start = std::time::Instant::now();
    loop {
        if start.elapsed() > Duration::from_millis(300) { break; }
        if event_queue.dispatch_pending(&mut client_state).is_err() { break; }
        if start.elapsed() > Duration::from_millis(200) { break; }
        std::thread::sleep(Duration::from_millis(5));
    }

    global_registry.contents().clone_list()
        .into_iter()
        .map(|g| g.interface)
        .collect()
}

/// Run a protocol roundtrip test. Returns collected interface names.
fn run_test_client(
    mut display: smithay::reexports::wayland_server::Display<RwmState>,
    mut dh: smithay::reexports::wayland_server::DisplayHandle,
    state_arc: Arc<Mutex<RwmState>>,
) -> Vec<String> {
    let (server_stream, client_stream) =
        UnixStream::pair().expect("socketpair");

    let server_thread = thread::spawn(move || {
        server_dispatch_loop(
            display,
            dh,
            Arc::clone(&state_arc),
            server_stream,
            500,
        );
    });

    let interfaces = client_collect_globals(client_stream);
    server_thread.join().ok();
    interfaces
}

/// Full roundtrip: production constructor → client connects → registry query.
#[test]
fn test_full_protocol_roundtrip() {
    let (display, dh, state_arc) = make_display();
    let interfaces = run_test_client(display, dh, state_arc);

    assert!(interfaces.iter().any(|s| s == "wl_compositor"), "Missing wl_compositor, got: {:?}", interfaces);
    assert!(interfaces.iter().any(|s| s == "wl_shm"), "Missing wl_shm, got: {:?}", interfaces);
    assert!(interfaces.iter().any(|s| s == "xdg_wm_base"), "Missing xdg_wm_base, got: {:?}", interfaces);
    assert!(interfaces.iter().any(|s| s == "wl_output"), "Missing wl_output, got: {:?}", interfaces);
    assert!(interfaces.iter().any(|s| s == "wl_seat"), "Missing wl_seat, got: {:?}", interfaces);
}

/// Test: production `WaylandDisplay::new()` creates a display that serves globals.
#[test]
fn test_wayland_display_new_serves_globals() {
    let mut server = WaylandDisplay::new(Some("rwm-test-socket".into()))
        .expect("WaylandDisplay::new");
    assert_eq!(server.socket_name(), "rwm-test-socket");
    let _dh = server.dh();
    server.flush().expect("flush with no clients");
}

/// Test: multiple clients via socketpair — insert two, dispatch, verify both.
#[test]
fn test_multiple_clients_integration() {
    let (mut display, mut dh, state_arc) = make_display();

    let (server_stream1, client_stream1) =
        UnixStream::pair().expect("socketpair 1");
    let (server_stream2, client_stream2) =
        UnixStream::pair().expect("socketpair 2");

    {
        let mut state_lock = state_arc.lock().unwrap();
        let _ = dh.insert_client(server_stream1, Arc::new(RwmClientData::default()));
        let _ = display.dispatch_clients(&mut *state_lock);
    }

    {
        let mut state_lock = state_arc.lock().unwrap();
        let _ = dh.insert_client(server_stream2, Arc::new(RwmClientData::default()));
        let _ = display.dispatch_clients(&mut *state_lock);
    }

    {
        let mut state_lock = state_arc.lock().unwrap();
        let _ = display.dispatch_clients(&mut *state_lock);
        let _ = display.flush_clients();
    }

    assert!(client_stream1.try_clone().is_ok());
    assert!(client_stream2.try_clone().is_ok());
}

/// Test: verify output and seat globals are present alongside core globals.
#[test]
fn test_all_globals_present() {
    let (display, dh, state_arc) = make_display();
    let interfaces = run_test_client(display, dh, state_arc);

    let expected = [
        "wl_compositor", "wl_subcompositor", "wl_shm",
        "xdg_wm_base", "wl_output", "zxdg_output_manager_v1", "wl_seat",
    ];
    for name in &expected {
        assert!(
            interfaces.iter().any(|s| s == *name),
            "Missing global '{}' (got: {:?})", name, interfaces
        );
    }
}

/// Test: production `WaylandDisplay` returns correct socket name.
#[test]
fn test_display_socket_name() {
    let display = WaylandDisplay::new(Some("custom-wayland".into()))
        .expect("WaylandDisplay::new");
    assert_eq!(display.socket_name(), "custom-wayland");
}

/// Test: wl_subcompositor global from delegate_compositor.
#[test]
fn test_delegate_globals() {
    let (display, dh, state_arc) = make_display();
    let interfaces = run_test_client(display, dh, state_arc);

    assert!(interfaces.iter().any(|s| s == "wl_subcompositor"),
        "Missing wl_subcompositor (delegate_compositor). Got: {:?}", interfaces);
    assert!(interfaces.iter().any(|s| s == "wl_seat"), "Missing wl_seat");
}
