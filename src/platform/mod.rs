//! Multi-backend platform abstraction.
//!
//! Each backend owns its native resources (X11 connections, Wayland displays,
//! DRM devices) and translates platform events into shared `Action`s that
//! flow through the state machine.  The shared core never imports X11 or
//! Smithay types — only the backend adapters do.
//!
//! Backend selection happens at startup via the `--backend` CLI flag or the
//! `WAYLAND_BACKEND` environment variable (falsy → fall back to X11).
//!
//! The X11 backend is the default and always available when the `x11`
//! feature is enabled.  The Wayland backend is behind the `wayland` feature
//! gate and requires Smithay / calloop.

pub mod x11;

#[cfg(feature = "wayland")]
pub mod wayland;

use std::error::Error;

/// Backend-agnostic event that flows into the shared state machine.
#[derive(Debug)]
pub enum PlatformEvent {
    /// Key press / release (shared Action payload).
    Key {
        key: u32,
        modifier_state: u32,
        pressed: bool,
    },
    /// Pointer motion event.
    Motion { x: f64, y: f64 },
    /// Pointer button press / release.
    Button {
        button: u32,
        pressed: bool,
        x: f64,
        y: f64,
    },
    /// Scroll event.
    Scroll {
        axis: ScrollAxis,
        value: f64,
    },
}

/// Scroll axis enumeration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollAxis {
    Vertical,
    Horizontal,
}

/// The platform abstraction trait.
pub trait Platform: Send + 'static {
    /// The platform-specific event source type.
    type EventSource;

    /// Initialize the backend, returning a new instance ready for `poll`.
    fn init() -> Result<Self, Box<dyn Error + Send + Sync>>
    where
        Self: Sized;

    /// Attempt to poll one event from this backend.
    fn poll(&mut self) -> Option<PlatformEvent>;

    /// Create a surface for a UI element (panel, popup, overlay).
    fn create_surface(&mut self, id: u64) -> Result<(), Box<dyn Error>>;

    /// Destroy a previously created surface.
    fn destroy_surface(&mut self, id: u64) -> Result<(), Box<dyn Error>>;

    /// Present a rendered frame (backend-specific flush/compose).
    fn present(&mut self) -> Result<(), Box<dyn Error>>;

    /// Signal that a shutdown is requested — backend should stop polling.
    fn request_shutdown(&self);

    /// Check whether shutdown was requested.
    fn shutdown_requested(&self) -> bool;
}
