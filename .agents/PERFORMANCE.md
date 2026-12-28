# Performance evidence (Phase 1)

No new measurements were taken in Phase 1. No optimization work has started; optimization (G5) is gated after X11 refactor/validation (G2), native Wayland (G3), and effects (G4). Performance-related findings below are code evidence only, not benchmarks.

## Existing optimization mechanisms observed in baseline (W04/W05)

- `src/simd.rs`: runtime-dispatched AVX2/AVX-512 kernels with scalar fallbacks and `RWM_SIMD` override (`scalar`/`avx2`/`avx512`); covers PipeWire RMS/peak, RGBA→ARGB premultiply, `soften_argb` blur, endian row swap, rounded-rect coverage/image premultiply; guarded with `#[cfg(target_arch = "x86_64")]` (no ARM NEON path observed).
- Caches: geometry/name/icon/dock-icon caches in `wm.rs:705–1121`; width cache `WIDTH_CACHE_MAX=512` (`bar.rs:77`); text shape cache `SHAPE_CACHE_MAX=1024` (`gl.rs:50`); status D-Bus data behind atomic dirty flag (`status.rs:473`); Wayland prior work wiki reports per-output wallpaper cache keyed by size (`rwm-bk-2`/wiki).
- Rendering: GL bloom ping-pong FBOs; Vulkan zero-copy DMA-BUF→DRI3 X pixmap path (`vk.rs:366`, `448–464`), opt-in `--vulkan`; `gl_api.rs` dispatch shim. Drag throttled at `DRAG_FRAME=16 ms` (`wm.rs:86`), bar animation tick ~60 Hz (`wm.rs:6248–6340`).
- Picom config (external): `use-damage=true`, `unredir-if-possible=true`, EGL/VSync/dithered-present; dual_kawase blur strength 6; liquid-glass enabled. No verification of interaction with rwm performance here.
- Hardware probe (W08, 2026-12-28): i915 CometLake-U, eDP-1 connected, HDMI-A-1 disconnected in current session; prior 2026-12-27 HDMI numbers below are historical.

## Prior documented measurements (from `/home/hi/llm-wiki`, not re-run)

- Sources: `/home/hi/llm-wiki/wiki/rwm/wayland-compositor-completion.md`, raw `wayland-native-presentation-progress.md`, `wayland-hdmi-window-input-progress.md`, `wayland-idle-cpu-multioutput-2026-12-27.md` (dated 2026-12-27).
- eDP-1 fullscreen EGL client on i915: `420.0 fps` async accepted direct scanout vs `60.2 fps` synchronized; `240` direct submissions; measures client frame callbacks, not input-to-photon latency.
- HDMI-A-1 1920x1080: `523.7 fps` async, `240` accepted async direct submissions (connector currently unplugged per W08 probe).
- Native multi-output idle CPU dropped from `309 ticks over 8 s` before wallpaper cache change to about `5 percent` after per-output cache keying; raw notes cite about `39 percent` after per-output bar change and about `100 percent` before it.
- VRR `NotSupported` on both connected connectors per prior Phase 0 doc (`rwm-bk/docs/wayland-phase0.md`); async page flip kernel capability advertised, Smithay upstream did not use async flag without patch per that doc and prior wiki notes.
- Prior wiki notes report permissions/paths and test artifacts under `/tmp/opencode`; not re-verified here.

## Current baseline

- X11 baseline on this branch has no runtime performance measurements in Phase 1. No optimization changes were made.
