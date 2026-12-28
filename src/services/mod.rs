//! Shared, display-server-neutral services.
//!
//! Audio capture, MPRIS player monitoring and control, status sampling, and
//! the Unix-socket bridge run independently of the X11/Wayland platform layer.
//! They communicate with the app loop through channels and polled state; the
//! legacy top-level module paths are kept as compatibility re-exports.

pub mod bridge;
pub mod mpris;
pub mod sound;
pub mod status;
