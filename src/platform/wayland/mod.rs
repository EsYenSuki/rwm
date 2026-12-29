//! Smithay-based Wayland backend.
//!
//! This module implements the Wayland compositor using Smithay 0.7.x.
//! It provides:
//! - Display server (ListeningSocket bound to a private temp directory)
//! - XDG-Shell surface handling
//! - Output management
//! - Seat (keyboard + pointer) input
//! - retained calloop event sources and runtime loop
//!
//! All of Smithay's types are confined to this module and its submodules.
//! The shared core never imports Smithay types.

pub mod display;
pub mod event;

#[cfg(test)]
pub mod tests;

pub use event::{WaylandEvent, WaylandEventSource, WaylandListenEvent, WaylandListenSource, WaylandRuntime};

/// Smithay Wayland backend.
///
/// Wraps a `WaylandDisplay` (Smithay state machine + listening socket) and
/// provides the `Platform` trait surface for the shared core.
pub struct WaylandPlatform {
    /// The Smithay display — owns compositor state, client list, globals.
    display: display::WaylandDisplay,
}

impl WaylandPlatform {
    /// Create a new Wayland backend.
    ///
    /// `display_name` is the socket filename (e.g. `"rwm-wayland-0"`). The
    /// actual path is `$TMPDIR/rwm-wl-<pid>-<unique>/<name>`; no environment
    /// variable is modified.
    pub fn new(
        display_name: Option<String>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let display = display::WaylandDisplay::new(display_name)?;
        Ok(Self { display })
    }

    /// Get the Smithay display handle.
    pub fn dh(&self) -> smithay::reexports::wayland_server::DisplayHandle {
        self.display.dh()
    }

    /// Borrow the underlying display.
    pub fn display(&self) -> &display::WaylandDisplay {
        &self.display
    }

    /// Mutably borrow the underlying display.
    pub fn display_mut(&mut self) -> &mut display::WaylandDisplay {
        &mut self.display
    }

    /// Consume the platform adapter and return the display for the runtime.
    pub fn into_display(self) -> display::WaylandDisplay {
        self.display
    }

    /// Get the full socket path for client connections.
    pub fn socket_path(&self) -> Option<&std::path::Path> {
        self.display.socket_path()
    }

    /// Get the socket name (filename).
    pub fn socket_name(&self) -> &str {
        self.display.socket_name()
    }
}

