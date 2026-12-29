//! Smithay-based Wayland backend.
//!
//! This module implements the Wayland compositor using Smithay 0.7.x.
//! It provides:
//! - Display server (WAYLAND_DISPLAY socket)
//! - XDG-Shell surface handling
//! - Output management
//! - Seat (keyboard + pointer) input
//! - calloop event source integration
//!
//! All of Smithay's types are confined to this module and its submodules.
//! The shared core never imports Smithay types.

pub mod display;
pub mod event;

#[cfg(test)]
pub mod tests;

use super::{Platform, PlatformEvent};

/// Smithay Wayland backend.
///
/// Wraps a `WaylandDisplay` (the Smithay state machine) and provides
/// the `Platform` trait surface for the shared core.
pub struct WaylandPlatform {
    /// The Smithay display — owns all compositor state.
    display: display::WaylandDisplay,
    /// Shutdown flag.
    shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Surface counter for unique IDs.
    surface_counter: std::sync::atomic::AtomicU64,
}

impl WaylandPlatform {
    /// Create a new Wayland backend, listening on the given display socket.
    /// If `display_name` is `None`, Smithay picks `wayland-0` automatically.
    pub fn new(display_name: Option<String>) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let display = display::WaylandDisplay::new(display_name)?;
        Ok(Self {
            display,
            shutdown: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            surface_counter: std::sync::atomic::AtomicU64::new(1),
        })
    }

    /// Get the Smithay display handle for event loop integration.
    pub fn dh(&self) -> smithay::reexports::wayland_server::DisplayHandle {
        self.display.dh()
    }

    /// Get a mutable reference to the display for dispatch.
    pub fn display_mut(&mut self) -> &mut display::WaylandDisplay {
        &mut self.display
    }

    /// Get the socket name for external verification.
    pub fn socket_name(&self) -> &str {
        self.display.socket_name()
    }
}

impl Platform for WaylandPlatform {
    type EventSource = event::WaylandEventSource;

    fn init() -> Result<Self, Box<dyn std::error::Error + Send + Sync>>
    where
        Self: Sized,
    {
        Self::new(None)
    }

    fn poll(&mut self) -> Option<PlatformEvent> {
        // Poll Smithay for events.
        // In production, this is handled by the event loop integration.
        None
    }

    fn create_surface(&mut self, _id: u64) -> Result<(), Box<dyn std::error::Error>> {
        Ok(())
    }

    fn destroy_surface(&mut self, _id: u64) -> Result<(), Box<dyn std::error::Error>> {
        Ok(())
    }

    fn present(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        self.display.flush()?;
        Ok(())
    }

    fn request_shutdown(&self) {
        self.shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn shutdown_requested(&self) -> bool {
        self.shutdown.load(std::sync::atomic::Ordering::SeqCst)
    }
}
