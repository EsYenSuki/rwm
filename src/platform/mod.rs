//! Multi-backend platform abstraction.
//!
//! Each backend owns its native resources (X11 connections, Wayland displays,
//! DRM devices) and translates platform events into shared `Action`s that
//! flow through the state machine.  The shared core never imports X11 or
//! Smithay types — only the backend adapters do.
//!
//! Backend selection happens at startup via the `--backend` CLI flag
//! (`--backend x11|wayland`).  The X11 backend is the default and always
//! available when the `x11` feature is enabled.  The Wayland backend is behind
//! the `wayland` feature gate and requires Smithay / calloop; requesting it
//! without the feature returns an explicit error instead of connecting to X11.

#[cfg(not(feature = "x11"))]
compile_error!("at least one backend feature must be enabled (x11 or wayland)");

pub mod x11;

#[cfg(feature = "wayland")]
pub mod wayland;

use std::error::Error;

/// Which backend the user requested via `--backend`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    X11,
    Wayland,
}

impl Default for Backend {
    fn default() -> Self {
        Self::X11
    }
}

/// Parse `--backend x11|wayland` from raw CLI args (without argv[0]).
///
/// Returns `(backend, remaining_args)`.  The caller keeps the non-flag args
/// (e.g. program names to spawn).  Unknown values or a missing argument return
/// an explicit error rather than terminating the process, so CLI behavior is
/// testable and feature-disabled builds report a precise message.
pub fn parse_backend(args: &[String]) -> Result<(Backend, Vec<String>), String> {
    let mut remaining = Vec::new();
    let mut backend = Backend::default();

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--backend" {
            if i + 1 >= args.len() {
                return Err("--backend requires an argument (x11 or wayland)".into());
            }
            i += 1;
            backend = match args[i].as_str() {
                "x11" => Backend::X11,
                "wayland" => Backend::Wayland,
                other => return Err(format!("unknown backend '{other}' (use x11 or wayland)")),
            };
        } else if let Some(value) = arg.strip_prefix("--backend=") {
            backend = match value {
                "x11" => Backend::X11,
                "wayland" => Backend::Wayland,
                other => return Err(format!("unknown backend '{other}' (use x11 or wayland)")),
            };
        } else {
            remaining.push(arg.clone());
        }
        i += 1;
    }

    Ok((backend, remaining))
}

/// Concrete platform instance selected at runtime.
///
/// `Platform` has a backend-specific `EventSource` associated type, so a
/// selected instance is a thin enum rather than a boxed trait object.
pub enum PlatformInstance {
    X11(x11::X11Platform),
    #[cfg(feature = "wayland")]
    Wayland(wayland::WaylandPlatform),
}

impl Platform for PlatformInstance {
    type EventSource = ();

    fn init() -> Result<Self, Box<dyn Error + Send + Sync>>
    where
        Self: Sized,
    {
        create_platform(Backend::default())
    }

    fn poll(&mut self) -> Option<PlatformEvent> {
        match self {
            Self::X11(platform) => platform.poll(),
            #[cfg(feature = "wayland")]
            Self::Wayland(platform) => platform.poll(),
        }
    }

    fn create_surface(&mut self, id: u64) -> Result<(), Box<dyn Error>> {
        match self {
            Self::X11(platform) => platform.create_surface(id),
            #[cfg(feature = "wayland")]
            Self::Wayland(platform) => platform.create_surface(id),
        }
    }

    fn destroy_surface(&mut self, id: u64) -> Result<(), Box<dyn Error>> {
        match self {
            Self::X11(platform) => platform.destroy_surface(id),
            #[cfg(feature = "wayland")]
            Self::Wayland(platform) => platform.destroy_surface(id),
        }
    }

    fn present(&mut self) -> Result<(), Box<dyn Error>> {
        match self {
            Self::X11(platform) => platform.present(),
            #[cfg(feature = "wayland")]
            Self::Wayland(platform) => platform.present(),
        }
    }

    fn request_shutdown(&self) {
        match self {
            Self::X11(platform) => platform.request_shutdown(),
            #[cfg(feature = "wayland")]
            Self::Wayland(platform) => platform.request_shutdown(),
        }
    }

    fn shutdown_requested(&self) -> bool {
        match self {
            Self::X11(platform) => platform.shutdown_requested(),
            #[cfg(feature = "wayland")]
            Self::Wayland(platform) => platform.shutdown_requested(),
        }
    }
}

/// Create the selected platform instance.
///
/// Returns `Err` when the requested feature is not compiled in (e.g.
/// `--backend wayland` without the `wayland` feature flag).
pub fn create_platform(
    backend: Backend,
) -> Result<PlatformInstance, Box<dyn Error + Send + Sync>> {
    match backend {
        Backend::X11 => Ok(PlatformInstance::X11(x11::X11Platform::init()?)),
        Backend::Wayland => {
            #[cfg(feature = "wayland")]
            {
                Ok(PlatformInstance::Wayland(wayland::WaylandPlatform::init()?))
            }
            #[cfg(not(feature = "wayland"))]
            {
                Err(
                    "Wayland backend requested but the `wayland` feature is not enabled; \
                     rebuild with `--features wayland` or use `--backend x11`"
                        .into(),
                )
            }
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parse_backend_defaults_to_x11() {
        let (backend, rest) = parse_backend(&args(&["xterm", "--vulkan"])).unwrap();
        assert_eq!(backend, Backend::X11);
        assert_eq!(rest, args(&["xterm", "--vulkan"]));
    }

    #[test]
    fn parse_backend_accepts_separate_and_equals_forms() {
        let (backend, rest) = parse_backend(&args(&["--backend", "wayland", "app"])).unwrap();
        assert_eq!(backend, Backend::Wayland);
        assert_eq!(rest, args(&["app"]));

        let (backend, rest) = parse_backend(&args(&["--backend=wayland"])).unwrap();
        assert_eq!(backend, Backend::Wayland);
        assert!(rest.is_empty());

        let (backend, _) = parse_backend(&args(&["--backend=x11"])).unwrap();
        assert_eq!(backend, Backend::X11);
    }

    #[test]
    fn parse_backend_reports_errors() {
        assert!(parse_backend(&args(&["--backend"])).is_err());
        assert!(parse_backend(&args(&["--backend", "drm"])).is_err());
        assert!(parse_backend(&args(&["--backend=drm"])).is_err());
    }

    #[cfg(not(feature = "wayland"))]
    #[test]
    fn wayland_without_feature_is_explicit_error() {
        let err = match create_platform(Backend::Wayland) {
            Ok(_) => panic!("wayland feature is disabled, create_platform must fail"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("wayland"), "unexpected error: {err}");
        assert!(err.contains("not enabled"), "unexpected error: {err}");
    }
}
