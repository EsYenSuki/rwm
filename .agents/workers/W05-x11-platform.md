# W05 — X11 config/IPC/animations/optimizations

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d43380689ffe26LpuyQdOYYJTe`
- Mode: read-only
- Scope: config, IPC, rendering backends, shaders, animations, SIMD/flags per `../FILE_OWNERSHIP.md`
- Status: completed; report integrated

## Evidence summary

- Config: all settings are compile-time `pub const` in `src/config.rs` (lines 1–303) and static keymap `src/keys.rs` (1–435); README line 50 confirms no runtime config format. Constants cover layout/gaps/border (`config.rs:142–259`), dock animation timings/sizes (`64–140`), clipboard (`192–212`), dim/DPMS (`213–216`), clock/audio visualizer (`261–303`), Vulkan flag (`168–176`). Classification: compile-time config shared-candidate; runtime config absent/needs-change.
- IPC/control surfaces:
  - Unix socket JSON line protocol in `src/rwm_bridge.rs` (`$XDG_RUNTIME_DIR/rwm-bridge.sock` or `/tmp/rwm-bridge.sock`), background reconnect thread, messages `query`/`youtube_state`/`set_volume`: shared-candidate.
  - D-Bus via zbus: NetworkManager WiFi in `src/status.rs` (~9, 494, 520, 833), notification service `src/notification.rs` (~23–27, 181, 239), MPRIS `src/mpris.rs` (~11–12, 124, 141).
  - No stdin/stdout control protocol or HTTP server; `main.rs:80–95` only `--vulkan`/commands.
- Animations:
  - Dock animation timings/config (`config.rs:64–140`), dock logic (`dock.rs`), wm animation loop `wm.rs:7913–8106`.
  - Clock audio visualizer/tick/roll (`config.rs:261–303`, `wm.rs:6248–6340`) with PipeWire RMS; `CLOCK_TEXT_ROLL_MS=1000`.
  - Clipboard `HoverAnimation`, `CardScrollAnimation`, `SearchAnimation` (`clipboard.rs` ~482–680).
  - Finder slide/fade/bloom; notification slide/fade/grow.
  - GLSL 120 Kawase bloom in `src/gl.rs` (~46–88), inline strings; GLSL 450 SPIR-V shaders in `src/shaders/quad.vert`/`quad.frag` (solid/texture/Kawase mode 1 4-tap, mode 2 8-tap).
- Rendering backends:
  - `src/egl.rs`: minimal EGL 1.5 X11 pixmap surface (`EGL_PLATFORM_X11_KHR`).
  - `src/gl.rs`: legacy GL compatibility context, GLSL 120, fixed-function matrix stack (`CompatGl`), bloom ping-pong FBOs, presentation direct pixmap or `ReadbackTarget` (`EGL_FALLBACK`).
  - `src/vk.rs`: Vulkan instance/device via ash, exportable DMA-BUF image imported to X11 via DRI3 pixmap/XRender picture; zero-copy, `--vulkan`.
  - `src/vk_render.rs`: GL-compat subset in Vulkan; SPIR-V shaders.
  - `src/gl_api.rs` (~593 lines): runtime dispatch every call on `VULKAN_ACTIVE` to GL or `vk_render`.
- Optimizations/caching:
  - `src/simd.rs`: AVX2/AVX512 runtime dispatch with scalar fallbacks and `RWM_SIMD` override; audio RMS/peak, premultiply, soften, BGRA/ARGB row swap, rounded-rect coverage, rounded image premultiply (x86_64 only per worker).
  - Caches: wm geom/name/icon/dock icon caches (`wm.rs:705–1121`); width cache `bar.rs:77` max 512; shape cache `gl.rs:50` max 1024; status D-Bus cached behind dirty flag (`status.rs:473`).

## Orchestrator caveats

- Worker line estimates for `wm.rs`/`vk_render.rs` differ slightly from actual `wc -l`; file:line anchors used where given.
- Classification of Vulkan as shared-candidate is evidence-only; final presentation still X11/XRender in baseline.
- No runtime config parser exists today; no design chosen.
