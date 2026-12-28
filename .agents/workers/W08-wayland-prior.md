# W08 — Prior Wayland implementation/hardware capabilities

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d43380680ffeOE7xKGQFeoOn95`
- Mode: read-only; `/home/hi/Projects/rwm-bk-2` has user changes and was not modified; safe read-only local probes only
- Scope: rwm-bk-2 Wayland modules/vendor Smithay/Cargo + `/home/hi/llm-wiki` rwm evidence + read-only GPU/DRM probes
- Status: completed; report integrated

## Hardware/probe evidence (worker, read-only; 2026-12-28)

- GPU: Intel CometLake-U GT2 [UHD Graphics] [8086:9b41] rev 02, kernel driver i915 (`lspci -nnk`); `/dev/dri/card1` and `/dev/dri/renderD128`; driver version sysfs present (atomic KMS).
- Current `/sys/class/drm` state: `card1-eDP-1` connected; `HDMI-A-1`, `DP-1`, `DP-2` disconnected (note: prior 2026-12-27 logs had HDMI connected; current probe reflects current state).
- Session: `loginctl` Type=x11, Active=yes, VTNr=1; currently running X11 `rwm --vulkan` with picom; seat `seat0` TTY1, libinput/udev available.
- Prior wiki/raw evidence: i915 async page flip + atomic async supported; eDP-1 1366x768@60, HDMI-A-1 1920x1080 modes; VRR not supported on connected outputs per rwm-bk phase0; GLES 3.2/EGL 1.5; async direct scanout test numbers recorded in `PERFORMANCE.md`.

## Framework/dependencies in rwm-bk-2

- Vendored Smithay `0.7.0` at `vendor/smithay/` commit `907cdaa774` (`RWM-PATCHES.md:3–9`); Cargo features include `backend_egl, backend_winit, backend_drm, backend_gbm, backend_libinput, backend_session_libseat, backend_udev, desktop, renderer_gl, use_system_lib, wayland_frontend` (`Cargo.toml:26`); deps include `wayland-protocols-wlr 0.3.12`, `input 0.10.0`, `ash 0.38`, `drm-ffi 0.9.1`, `zbus 5.19`, `pipewire 0.10.1`, `xcursor 0.3.12`.
- Smithay/vendor protocol coverage reported: `wp_tearing_control_v1`, `wp_presentation_time`, `wp_linux_dmabuf_v1`, `wp_viewporter`, `wlr_layer_shell_v1`, `wlr_foreign_toplevel_list_v1`, `wlr_screencopy_v1`, `xdg_shell`, `xdg_activation_v1`, `ext/wlr_data_control`, primary selection, idle-inhibit/notify, fractional-scale, drm syncobj, input-method/virtual-keyboard, text-input, session-lock, relative-pointer/pointer-constraints/gestures/warp, virtual-pointer, content-type, image-copy-capture (these are vendor/Smithay capabilities; rwm-bk-2 integration varies).

## Implementation modules in rwm-bk-2

- `src/wayland/mod.rs:10–37`: `run` nested winit, `run_drm` native, `probe_drm`.
- `winit.rs` nested backend; `drm.rs` native GBM/GLES/KMS multi-output, direct scanout (`ALLOW_PRIMARY_PLANE_SCANOUT_ANY` ~177, `PrimaryPlaneElement::Element` ~185), tearing/async gating (~186–211, driver capability ~242–244, exposes `wp_tearing_control_v1` global ~439–444, vblank/session events ~465–511); `drm_probe.rs` read-only ioctl probe (capabilities ~52–63); `tearing.rs` tearing control (~32/92–98).
- Per-monitor/state/layout/input/handlers: `monitor.rs` untracked per-monitor View; `layout.rs` 1004 changed lines; `state.rs` 1144 changed lines; `input.rs` 653 lines pointer/keyboard/drag-drop/VT switch; `handlers.rs` 511 lines xdg-shell/surface/popup grabs/focus.
- UI/effects/tray: `bar.rs` per-monitor bar/glass/visualizer; `sni.rs` SNI+DBusMenu with KDE watcher alias; `tray_menu.rs` untracked DBusMenu; `finder.rs`, `notify.rs`, `clipboard.rs`; untracked `effects.rs` (liquid glass etc.), `backdrop_pipeline.rs` (screen-blur), `animation_curve.rs`, `window_animation.rs`, `wallpaper.rs` per-output size cache, `modes.rs`, `screencopy.rs`, `dock.rs`, `workspace.rs`, `control.rs`.
- Tearing flow documented: client opt-in via `wp_tearing_control_v1`; compositor only async when fullscreen client eligible + primary plane/no overlays; driver capability gate; rejected async retried sync; `RWM_DRM_*` env paths.
- Input: libseat session, libinput udev, VT switching Ctrl+Alt+F1..F12, pointer/keyboard/drag-drop/cursor shape, clipboard data-control.

## Uncommitted status (read-only verified earlier)

- `rwm-bk-2` modified 33 tracked files; untracked 15 Wayland modules + vendored `vendor/smithay/**`; prior worker diff stat ~+4635/−1032; user changes preserved untouched.

## Documented vs unverified

- Documented in wiki: i915 async-page-flip capability, 420.0 fps async / 60.2 fps vsync eDP-1, 523.7 fps HDMI, multi-output smoke run, popup/cursor/DBusMenu mock tests, per-monitor tests, wallpaper cache idle CPU drop, async rejection fallback code; see `PERFORMANCE.md` and `TEST_RESULTS.md`.
- Unverified/blockers: current session is X11 and HDMI physically unplugged; on-screen multi-output/per-monitor behavior; VT resume/hotplug; live tray DBusMenu refresh; real game/Vulkan client scanout and input-to-photon latency; liquid-glass/picom effect implementation mapping against authoritative config/shaders (W09 analysis completed; port not implemented/verified); full X11 `wm.rs` parity (~410 functions referenced; many remaining); finder/notification/clipboard single-monitor ownership unverified.

## Classification summary

- shared-candidate: Smithay vendor/driver capabilities, drm_probe, DRM/EGL/GLES capabilities.
- Wayland-specific: DRM/KMS backend, tearing protocol, libseat/libinput, Wayland protocols/UI modules.
- partial: direct scanout, multi-output/per-monitor state, effects/glass, tray, full X11 parity.
- needs-change: picom effect implementation mapping (W09 evidence integrated in `../PICOM_COMPATIBILITY.md`), remaining X11 property/state/dock/PiP/dual-axis fullscreen parity, VT/hotplug, live trays, real game scanout, single-monitor overlays.
