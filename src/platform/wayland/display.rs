//! Smithay display server setup.
//!
//! Creates the Wayland display socket and initializes the compositor state
//! with xdg-shell, outputs, and seat support.

use std::env;

use smithay::output::Output;
use smithay::reexports::wayland_server::{Client, DisplayHandle};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

/// User data attached to each Wayland client.
pub struct RwmClientData {
    compositor_state: smithay::wayland::compositor::CompositorClientState,
}
impl Default for RwmClientData {
    fn default() -> Self {
        Self {
            compositor_state: Default::default(),
        }
    }
}
impl smithay::reexports::wayland_server::backend::ClientData for RwmClientData {}

/// State type for the Wayland compositor.
pub struct RwmState {
    xdg_shell: smithay::wayland::shell::xdg::XdgShellState,
    compositor: smithay::wayland::compositor::CompositorState,
    shm: smithay::wayland::shm::ShmState,
    output: smithay::wayland::output::OutputManagerState,
    output_instance: Output,
    seat: smithay::input::SeatState<Self>,
}

impl RwmState {
    /// Create RwmState and register all globals (compositor, shm, xdg-shell,
    /// output, output-manager, seat).
    pub fn new_with_globals(dh: &DisplayHandle) -> Self {
        let xdg_shell =
            smithay::wayland::shell::xdg::XdgShellState::new::<RwmState>(dh);
        let compositor =
            smithay::wayland::compositor::CompositorState::new::<RwmState>(dh);
        let shm =
            smithay::wayland::shm::ShmState::new::<RwmState>(dh, vec![]);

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
            Some(smithay::output::Mode { size: (1920, 1080).into(), refresh: 60000 }),
            Some(smithay::utils::Transform::Normal),
            Some(smithay::output::Scale::Integer(1)),
            Some((0, 0).into()),
        );

        let output_manager =
            smithay::wayland::output::OutputManagerState::new_with_xdg_output::<RwmState>(dh);

        let mut seat = smithay::input::SeatState::new();
        let _seat = seat.new_wl_seat(dh, "default");

        Self {
            xdg_shell, compositor, shm, output: output_manager,
            output_instance: output, seat,
        }
    }

    pub fn output(&self) -> &Output {
        &self.output_instance
    }

    /// Return the number of tracked xdg_toplevel surfaces.
    pub fn toplevel_count(&self) -> usize {
        self.xdg_shell.toplevel_surfaces().len()
    }

    pub fn update_output(&self, mode: smithay::output::Mode, scale: smithay::output::Scale) {
        self.output_instance
            .change_current_state(Some(mode), Some(smithay::utils::Transform::Normal), Some(scale), Some((0, 0).into()));
    }
}

// ─── Smithay Handler Traits ────────────────────────────────────────────────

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

    fn commit(&mut self, _surface: &WlSurface) {}

    fn destroyed(&mut self, _surface: &WlSurface) {}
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
        surface.with_pending_state(|state| {
            use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
            state.states.set(xdg_toplevel::State::Activated);
        });
        surface.send_configure();
    }

    fn new_popup(&mut self, _surface: smithay::wayland::shell::xdg::PopupSurface, _positioner: smithay::wayland::shell::xdg::PositionerState) {}

    fn grab(
        &mut self, _surface: smithay::wayland::shell::xdg::PopupSurface,
        _seat: smithay::reexports::wayland_server::protocol::wl_seat::WlSeat,
        _serial: smithay::utils::Serial,
    ) {}

    fn reposition_request(&mut self, _surface: smithay::wayland::shell::xdg::PopupSurface, _positioner: smithay::wayland::shell::xdg::PositionerState, _token: u32) {}
}

impl smithay::input::SeatHandler for RwmState {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut smithay::input::SeatState<Self> {
        &mut self.seat
    }

    fn focus_changed(&mut self, _seat: &smithay::input::Seat<Self>, _focused: Option<&Self::KeyboardFocus>) {}
    fn cursor_image(&mut self, _seat: &smithay::input::Seat<Self>, _image: smithay::input::pointer::CursorImageStatus) {}
    fn led_state_changed(&mut self, _seat: &smithay::input::Seat<Self>, _led_state: smithay::input::keyboard::LedState) {}
}

smithay::delegate_compositor!(RwmState);
smithay::delegate_shm!(RwmState);
smithay::delegate_output!(RwmState);
smithay::delegate_seat!(RwmState);
smithay::delegate_xdg_shell!(RwmState);

// ─── Display wrapper ───────────────────────────────────────────────────────

/// Smithay Wayland compositor display.
pub struct WaylandDisplay {
    display: smithay::reexports::wayland_server::Display<RwmState>,
    state: RwmState,
    socket_name: String,
}

impl WaylandDisplay {
    /// Create a new Wayland display socket.
    ///
    /// Sets `WAYLAND_DISPLAY` so client libraries auto-connect.
    pub fn new(display_name: Option<String>) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let socket_name = display_name.unwrap_or_else(|| String::from("wayland-0"));

        unsafe { std::env::set_var("WAYLAND_DISPLAY", &socket_name) };

        let display = smithay::reexports::wayland_server::Display::<RwmState>::new()?;
        let dh = display.handle();
        let state = RwmState::new_with_globals(&dh);

        Ok(Self { display, state, socket_name })
    }

    /// Return the socket name.
    pub fn socket_name(&self) -> &str {
        &self.socket_name
    }

    /// Get the display handle.
    pub fn dh(&self) -> smithay::reexports::wayland_server::DisplayHandle {
        self.display.handle()
    }

    /// Flush pending events to connected clients.
    pub fn flush(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        self.display.dispatch_clients(&mut self.state)?;
        self.display.flush_clients()?;
        Ok(())
    }

    /// Dispatch client events and flush. Returns number of events.
    pub fn dispatch(&mut self) -> Result<usize, Box<dyn std::error::Error>> {
        let count = self.display.dispatch_clients(&mut self.state)?;
        self.display.flush_clients()?;
        Ok(count)
    }

    /// Check if the display is open.
    pub fn is_open(&self) -> bool {
        true
    }

    /// Create a calloop event source for this display's socket.
    ///
    /// The returned source should be registered with calloop; when it fires,
    /// the event loop should call `dispatch()` or `flush()` on this display.
    pub fn create_event_source(&self) -> crate::platform::wayland::event::WaylandEventSource {
        crate::platform::wayland::event::WaylandEventSource::new(&self.display)
    }
}

/// Get the current `WAYLAND_DISPLAY` value.
pub fn display_name() -> Option<String> {
    env::var("WAYLAND_DISPLAY").ok()
}
