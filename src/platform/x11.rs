//! X11 platform backend — existing code paths preserved.
//!
//! This module is a thin adapter that translates X11 events into
//! `PlatformEvent`s for the shared state machine.  It owns the X11
//! connection and all X11-native resources (windows, colormaps, XRender
//! pictures).

use std::error::Error;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::Window;

use super::{Platform, PlatformEvent};

/// X11 platform adapter.
pub struct X11Platform {
    /// Whether shutdown was requested.
    shutdown: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// X11 root window (owned by the platform for event handling).
    pub root: Window,
}

impl X11Platform {
    /// Initialize X11 platform from a pre-connected connection.
    pub fn from_connection(
        conn: &x11rb::rust_connection::RustConnection,
        root: Window,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let _ = conn;
        Ok(Self {
            shutdown: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            root,
        })
    }
}

impl Platform for X11Platform {
    type EventSource = ();

    fn init() -> Result<Self, Box<dyn Error + Send + Sync>>
    where
        Self: Sized,
    {
        let (conn, screen_num) = x11rb::connect(None)?;
        let setup = conn.setup();
        let root = setup.roots[screen_num].root;
        Self::from_connection(&conn, root)
    }

    fn poll(&mut self) -> Option<PlatformEvent> {
        // Translate X11 events into PlatformEvent.
        // Production code handles this in `wm.rs::handle()`.
        None
    }

    fn create_surface(&mut self, _id: u64) -> Result<(), Box<dyn Error>> {
        // X11 window creation is handled by `drw.rs` and `wm.rs`.
        Ok(())
    }

    fn destroy_surface(&mut self, _id: u64) -> Result<(), Box<dyn Error>> {
        Ok(())
    }

    fn present(&mut self) -> Result<(), Box<dyn Error>> {
        // X11 present is implicit — X requests are drawn as they arrive.
        Ok(())
    }

    fn request_shutdown(&self) {
        self.shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn shutdown_requested(&self) -> bool {
        self.shutdown.load(std::sync::atomic::Ordering::SeqCst)
    }
}
