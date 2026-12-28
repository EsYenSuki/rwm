# Dependencies and reference inventory

## Current X11 baseline (`Cargo.toml`)

- Rust edition 2024, package `rwm` 0.1.0.
- Crates: `frizbee 0.13` (`safe_read`), `gl 0.14`, `input 0.10.0`, `freetype-sys 0.20.1`, `image 0.25.10`, `libc 0.2.191`, `serde 1.0` (derive), `serde_json 1.0`, `smallvec 1.16`, `pipewire 0.10.1`, `resvg 0.45.1`, `x11 2.21.0` (xlib, xft, xrender, xcursor, dpms), `x11rb 0.14.0` (randr, shape, xfixes, xkb, xinput, xtest, dri3, allow-unsafe-code), `ash 0.38` (loaded), `zbus 5.19`.
- `.cargo/` config exists; not modified/inspected for builds in Phase 1.
- No runtime config crate/parser present; config is compile-time (`README.md:50`).
- No Wayland/Smithay dependency in this branch (wayland code exists only in external dirty dirs).

## External/source references (read-only evidence)

- `/home/hi/Projects/rwm-bk`: existing refactor/Wayland work, commit `094a00a` (`wayland : phase 0 - 8a`), dirty with 17 modified + 1 untracked file; docs `docs/wayland-phase*.md`; extracted backend-neutral `src/core/*`; no writes performed.
  - Dependencies/features reported by W07: Smithay git `907cdaa` `0.7.0`, Rust `1.100.1`; features `backend_drm, backend_gbm, backend_egl, backend_libinput, backend_udev, backend_session_libseat, renderer_gl, renderer_multi, renderer_pixman, desktop, wayland_frontend, xwayland` (`Cargo.toml:28–42`).
- `/home/hi/Projects/rwm-bk-2`: prior Wayland checkpoints, commits `1b677c9`/`85ca7d7`, 33 modified tracked files, untracked 15 Wayland modules and vendored `vendor/smithay`; no writes performed.
  - Dependencies reported by W08: vendored Smithay `0.7.0` at `vendor/smithay/` commit `907cdaa774` (`RWM-PATCHES.md:3–9`); features include `backend_egl, backend_winit, backend_drm, backend_gbm, backend_libinput, backend_session_libseat, backend_udev, desktop, renderer_gl, use_system_lib, wayland_frontend` (`Cargo.toml:26`); `wayland-protocols-wlr 0.3.12`, `input 0.10.0`, `ash 0.38`, `drm-ffi 0.9.1`, `zbus 5.19`, `pipewire 0.10.1`, `xcursor 0.3.12`; vendor protocol coverage list in `ARCHITECTURE.md`.
- `/home/hi/llm-wiki`: prior requirements/progress articles and raw notes for rwm Wayland (2026-12-27); read-only query in Phase 1.
- Picom (authoritative, read-only):
  - `PICOM_SOURCE_PATH=/home/hi/Projects/picom` — branch `feature/workspace-zoom-liquidglass`, HEAD `8ebe748664ea22dc8e463c839da9366052f2c94c`; other ref `next` at `244c795`; untracked local `src/backend/gl/anime4k.c`/`.h`; no tracked modifications.
  - `PICOM_CONFIG_PATH=/home/hi/.config/AnDWM/scripts/picom.conf` — 10,583 bytes, mtime 2026-12-23 19:02:22 +0700.
  - `SHADER_PATH=none` — shaders embedded in Picom source/patch (`GLSL 330` strings in `shaders.c`/`blur.c`, untracked Anime4K runner).
  - `OPTIONAL_REFERENCE_PATHS=none` — `/home/hi/Projects/picom-2` not inspected.
  - Build/effect requirements observed by W09: GL 3.3+/GLSL 330, FBO/ping-pong textures, multiple texture units (8+ used), `GL_EXT_EGL_image_storage`; EGL backend in config; `vsync=true`, `dithered-present=true`, `blur-method=dual_kawase`, `blur-strength=6`, `liquid-glass=true`.
- Note: `/home/hi/.config/mango/config.conf` appeared in prior wiki raw notes; the user's current authoritative config is `/home/hi/.config/AnDWM/scripts/picom.conf`. Do not rely on the older path.
- Hardware probe (W08, read-only, 2026-12-28): Intel CometLake-U GT2 UHD Graphics `[8086:9b41]`, driver `i915`; `/dev/dri/card1`, `/dev/dri/renderD128`; `eDP-1` connected, `HDMI-A-1`/`DP-1`/`DP-2` disconnected; live session `Type=x11`, `Active=yes`, `VTNr=1`, seat `seat0`. i915 driver capability bits reported: async page flip, atomic async, DMA-BUF modifiers, syncobj, timeline syncobj (from `drm_probe`/prior wiki; not re-probed for capability values by orchestrator).

## System/framework evidence (W13/W14, 2026-12-28)

- Host: Linux 7.4.0 x86_64, Rust/cargo 1.100.1, Intel CometLake-U i915.
- System libs/headers: wayland-server/client 1.26.0; wayland-protocols 1.50; libdrm 2.4.134; Mesa GBM 26.3.3; libinput 1.33.1; EGL 1.5 (EGL_EXT_platform_wayland, EGL_MESA_platform_gbm); Vulkan 1.4.370 (intel/radeon); libxkbcommon 0.9.3 (xkbcommon-x11 pkg-config absent/headers absent); XCB 1.17.0; Xwayland present at `/usr/bin/Xwayland`.
- wlroots 0.20.3 installed (`libwlroots-0.20.so`, 123 headers, features including DRM/X11/libinput/Xwayland/GLES2/Vulkan/GBM/udmabuf/session/color-management) but **no Rust bindings/cached crates and no prior use**; FFI via cached bindgen 0.72.1 would be required.
- Cached Rust crates: Smithay 0.7.1 (registry) and git checkout `907cdaa7` matching rwm-bk; rwm-bk-2 vendored Smithay with patches; wayland-server 0.31.14, wayland-protocols 0.32.13, wayland-protocols-wlr 0.3.12, wayland-protocols-experimental-20251230, wayland-backend 0.3.17, wayland-sys 0.31.11, wayland-cursor 0.31.14, wayland-egl 0.32.11, wayland-scanner 0.31.11, smithay-client-toolkit 0.21.1, calloop 0.14.5, drm 0.14.1, gbm 0.18.0, libseat 0.2.4, drm-ffi 0.9.1, input 0.10.0, ash 0.38, winit 0.31.0-beta.5, bindgen 0.72.1.
- rwm-bk Wayland modules 27 files ~9K LOC; rwm-bk/rwm-bk-2 combined ~13–15K Wayland Rust lines; rwm-bk adds ~62K LOC total external worktree. Details in `workers/W13-framework-tradeoffs.md` and `workers/W14-rendering-presentation.md`.

## Tooling / model inventory

- OpenCode model discovery reports 19 models from provider `local` (`PSU Dot Blue`); used `local/PSU-LLM2/psu-qwen` for all workers.
- No pricing/token fields were returned by the model listing or subagent responses; recorded as unknown in `MODEL_USAGE.md`.
- Initial policy bootstrap model recorded from parent brief as `openai/gpt-6.3-astra`; not called by Phase 1 orchestrator/workers.
