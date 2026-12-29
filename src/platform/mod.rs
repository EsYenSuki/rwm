//! Backend selection.
//!
//! The X11 backend runs through `wm.rs`; the Wayland backend runs through
//! `platform::wayland`.  The shared core never imports X11 or Smithay types.
//!
//! Backend selection happens at startup via the `--backend` CLI flag
//! (`--backend x11|wayland`).  The X11 backend is the default and always
//! available when the `x11` feature is enabled.  The Wayland backend is behind
//! the `wayland` feature gate and requires Smithay / calloop; requesting it
//! without the feature returns an explicit error instead of connecting to X11.

#[cfg(not(feature = "x11"))]
compile_error!("at least one backend feature must be enabled (x11 or wayland)");


#[cfg(feature = "wayland")]
pub mod wayland;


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
}
