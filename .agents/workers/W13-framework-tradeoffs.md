# W13 — Framework tradeoff evidence (Wayland compositor)

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d432d231cffefmEfWq608cCemW`
- Mode: read-only system/cache/repo inspection; no writes/builds/tests
- Scope: system libraries/headers/pkg-config/cargo caches, `/home/hi/Projects/rwm`, `rwm-bk`, `rwm-bk-2`, wiki
- Status: completed; factual evidence only, no architecture recommendation by worker

## System facts (verified by worker)

- Host Linux 7.4.0 Arch x86_64, Rust 1.100.1, cargo 1.100.1; Intel CometLake-U i915.
- Wayland server/client `1.26.0` (`/usr/lib/pkgconfig/wayland-server.pc`); wayland-protocols `1.50` headers `/usr/include/wayland-protocols/`.
- libdrm `2.4.134`; Mesa GBM `26.3.3`; libinput `1.33.1`; EGL 1.5 GLVND with `EGL_EXT_platform_wayland` and `EGL_MESA_platform_gbm`; Vulkan `1.4.370` (`libvulkan_intel/radeon` present).
- libxkbcommon `0.9.3`; headers; xkbcommon-x11 pkg-config absent / headers absent; XCB `1.17.0`; Xwayland `/usr/bin/Xwayland` runtime present.
- wlroots `0.20.3`: `libwlroots-0.20.so`, 123 headers under `/usr/include/wlroots-0.20/`, pkg-config features have DRM/X11/libinput/XWayland/GLES2/Vulkan/GBM/udmabuf/session/color-management; **no wlroots Rust bindings/crates in cargo registry or git cache**; prior use in rwm projects none.

## Crate/cache evidence

- Smithay `0.7.1` cached in cargo registry, git checkout `907cdaa7` (2026-12-22) matching rwm-bk pin; rwm-bk-2 vendored Smithay copy with `RWM-PATCHES.md` async page-flip adaptation.
- Smithay vendor features: backend_drm, gbm, egl, libinput, udev, session_libseat, winit, x11, vulkan, desktop, renderer_gl, renderer_pixman, renderer_multi, wayland_frontend, xwayland, backend_libei.
- Cached Wayland crates: `wayland-server 0.31.14`, `wayland-protocols 0.32.13`, `wayland-protocols-wlr 0.3.12`, `wayland-protocols-experimental-20251230`, `wayland-backend 0.3.17`, `wayland-sys 0.31.11`, `wayland-cursor 0.31.14`, `wayland-egl 0.32.11`, `wayland-scanner 0.31.11`; plus `smithay-client-toolkit 0.21.1`, `calloop 0.14.5`, `drm 0.14.1`, `gbm 0.18.0`, `libseat 0.2.4`, `drm-ffi 0.9.1`, `input 0.10.0`, `ash 0.38`, `winit 0.31.0-beta.5`, `bindgen 0.72.1`.
- Smithay protocol coverage listed includes XDG shell/decorations/dialogs, layer-shell, wlr-foreign-toplevel, fractional-scale, alpha-modifier, content-type, idling, pointer constraints/gestures, text-input-v3, input-method-v2, virtual keyboard/pointer, screencopy/image-capture, DRM lease/syncobj, session-lock, DMABUF, shm, single-pixel-buffer, data-device (WLR/ext/primary), tablet-v2. XWayland subsystem + X11 backend.
- Renderers: GLES2, OpenGL, Pixman CPU, Glow, Vulkan, multi-compositing; input libinput/udev/xkb/pointer/cursor/touch/tablet; offline build feasible from caches/vendor.

## Comparison evidence (dimensions)

- **Smithay**: native Rust, comprehensive protocol/DRM/XWayland support, prior integration in rwm-bk/rwm-bk-2 (~13–15K Wayland Rust lines across ~27–29 files; rwm-bk adds core extraction), vendor patches; offline viable.
- **wlroots 0.20**: system C library/headers present with equivalent feature set, but no Rust bindings/prior use; bindgen/FFI needed; C ABI changes between minor versions; scene/damage/allocators largely C-internal; offline viable.
- **Direct libwayland/libdrm/GBM/EGL/Vulkan**: all libs/crates cached; must implement all protocol handlers, atomic DRM/pageflip/vblank/planes/cursors/damage/input/XWayland from scratch; highest effort.
- **Other**: no other compositor framework found (winit/calloop not compositors). Existing rwm src ~51K LOC; rwm-bk adds ~62K LOC incl. Wayland port.

## Orchestrator note

- This report is decision-support evidence only; architecture choice was deferred to the single authorized openai/gpt-6.1-terra Phase 2 planning call.
