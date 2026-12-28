# W14 — Rendering/presentation/DRM/input tradeoff evidence

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d432d2319ffeoZssKARbfg6gRY`
- Mode: read-only system/code/wiki inspection; no writes/builds/tests
- Scope: `/home/hi/Projects/rwm`, `rwm-bk`, `rwm-bk-2`, `/home/hi/llm-wiki`
- Status: completed; factual evidence only

## Rendering API evidence

- rwm X11: GL path EGL 1.5 + legacy compatibility context/GLSL 120 inline strings (`gl.rs`); Vulkan path `vk_render.rs` (3,148 lines) precompiled SPIR-V quad shader, DMA-BUF exported and imported into X11 via DRI3 zero-copy (`gl.rs:1281–1308`, `vk.rs`); Vulkan frame completion uses eventfd (`vk_render.rs:1724`).
- rwm-bk Wayland: EGL/GLES 3.2 on i915 Mesa 26.3.1; Smithay `GlesRenderer` with renderer_gl; i915 supports Instancing/Renderbuffer/Blit/_10Bit/Fencing/ExportFence/Debug per prior phase0 notes.
- Picom shader transferability: Picom GLSL 330 with explicit layout uniforms cannot be pasted into Smithay custom pixel shader that prepends `#version 100` (prior note); GLES 3.2 FBOs support dual-Kawase/effects but shader/version/precision adaptation required.
- Damage: Smithay `OutputDamageTracker` used in winit path; DRM submits damage from compositor; `damage_since` on elements and scissor supported via renderer element draw damage arrays (`effects.rs`).

## KMS/DRM evidence

- Atomic KMS: DRM device opened nonblocking; `is_atomic()` checked (`drm.rs:238–241`); Smithay `DrmCompositor` atomic plane assignment.
- Scanout flags: `ALLOW_PRIMARY_PLANE_SCANOUT` format-match vs `ALLOW_PRIMARY_PLANE_SCANOUT_ANY`; rwm-bk-2 uses ANY at `drm.rs:176`. Underlay planes block primary (`Smithay mod.rs:3073–3089`). `ALLOW_OVERLAY_PLANE_SCANOUT` exists, not used by rwm prior work; i915 has 3 planes (45/71/97) 15–16 formats per prior phase0.
- Multi-output: prior run tested eDP-1 1366x768 + HDMI-A-1 1920x1080 both submitted frames without errors; each output owns DrmCompositor (`drm.rs:49–53`). Current hardware HDMI unplugged per Phase 1 probe.
- Async/tearing: `FrameFlags::ALLOW_ASYNC_PAGE_FLIP` with fallback to sync on rejection (`Smithay mod.rs:2458`); rwm gates on i915 async cap, fullscreen, opt-in, primary plane, no overlays (`drm.rs:186–210`). Prior measurements eDP-1 420 fps async vs 60.2 sync; HDMI 523.7 fps async (2026-12-27 logs, not rerun).
- Explicit sync: `supports_syncobj_eventfd()`; `DrmSyncobjState` + handler (`drm.rs:445–447`, `handlers.rs:371–373`); probe supports syncobj/timeline syncobj; not yet used end-to-end in presentation path.
- Presentation time: `wp_presentation_feedback` HwClock|HwCompletion when monotonic available; fixed refresh for sync, Unknown for async (`drm.rs:581–601`).
- Nonblocking configure/commit: Smithay desktop handles configure/ack serials; rwm code uses `commit_buffer_handler` (`compositor.rs:1818`), XWayland configure (`phase5.md:24`); no custom serial tracking observed.

## Cursor/input/session/protocols

- Cursor: `DrmCompositor::cursor_size()` sizing; cursor element tracked (`drm.rs:371`, `187`); `SoftwareCursor` loads Xcursor theme/hotspot (`cursor.rs:1–36`) with `Kind::Cursor`; per-output cursor generated per DrmBackend call, theme loaded once, pointer position per submit.
- Input: libinput + libseat; per-device profiles (VXE flat accel -0.8, ELAN1200 tap+natural scroll); VT switch via `session.change_vt`; ActivateSession/PauseSession handlers/resume code present, hardware VT resume unverified.
- XWayland: XWaylandShellState/X11Wm, X11 map to ClientSurface::X11 same buffer path; xdg-decoration always ServerSide (`handlers.rs:546–560`).
- Clipboard/capture: `zwlr_data_control` not implemented; X11 clipboard bridge remains; `zwlr_screencopy_manager_v1` behind `RWM_ENABLE_SCREENCOPY` with software cursor overlay; idle-inhibit global absent (`config.rs:32` only); layer-shell/screencopy gaps per prior docs.
- Known prior gaps: scanout blockers (toggle, fullscreen only, non-opaque, effects, unredir, overlays, non-dmabuf, multi-output); wallpaper cache keyed size but not format/stride; no input-to-photon latency measurement; hotplug connector handling unverified; explicit sync unused end-to-end; `wp_tearing_control_v1` global in rwm-bk-2 but fullscreen/transparent eligibility not tested; XWayland scanout format eligibility not tested; damage precision on nested path unknown.

## Unverified on hardware

Per-monitor tags/focus/fullscreen/bar placement, VT resume after switch, multi-output hotplug, hardware cursor plane actual use, explicit sync end-to-end, scanout rejection retry latency, overlay-plane negotiation, tearing on non-fullscreen/transparent clients, XWayland scanout eligibility, nested damage precision.
