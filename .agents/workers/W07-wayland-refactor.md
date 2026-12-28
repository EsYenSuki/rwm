# W07 — Existing refactor/Wayland inventory (rwm-bk)

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d43380683ffehcJW5U13Cdrgn2`
- Mode: read-only; `/home/hi/Projects/rwm-bk` has user changes and was not modified
- Scope: `src/core/*`, `src/wayland/*`, main/Cargo/docs in rwm-bk
- Status: completed; report integrated

## Evidence summary

- Framework: Smithay git-pinned `907cdaa` (`0.7.0`, Rust 1.100.1); features `backend_drm, backend_gbm, backend_egl, backend_libinput, backend_udev, backend_session_libseat, renderer_gl, renderer_multi, renderer_pixman, desktop, wayland_frontend, xwayland` (`Cargo.toml:28–42`). Backends: native DRM/KMS (`wayland/backend/drm.rs`: libseat, GBM, per-output DrmCompositor, atomic KMS), nested winit (`backend/winit.rs`), libinput/udev (`backend/input.rs`), scanout policy (`backend/scanout.rs`: 7-blocker gate and toggle). XWayland integration (`compositor.rs:69–72`, `XwmHandler`), GLES renderer.
- Protocols in rwm-bk: xdg-shell toplevel (`map_toplevel` ~`compositor.rs:1010`), XWayland (`map_x11_window` ~1051), seat kb/ptr + keybinding dispatch (~695), DMABUF, SHM, data device partial (`own_clipboard` ~1310; no DND), output management xdg-output/multi-output layout (`drm.rs:91`); pointer constraints initialized but handlers absent; layer-shell absent (UI compositor-drawn); screencopy absent (deferred `bindings.rs:123`); SNI tray placeholder (`tray_sni/mod.rs`); no notification module; no audio/brightness yet (deferred `bindings.rs:124–125`).
- Shared core in rwm-bk `src/core/`: geometry, tree (`LeafId=u32`), floating, tags, keymap (`wayland_extra_bindings` ~`keymap.rs:496`), gesture, rules (`resolve_rules`, last matching wins), ui_inventory; `core/mod.rs:1–9` doc states backend-neutral. `wayland/scene.rs:209` uses core tree; `compositor.rs:74–77` uses geometry/tags/rules; X11 re-exports in phase1 docs (`tree.rs`, `keys.rs`) indicate partially wired shared core on X11 side, despite worker summary saying not wired; verify before future decisions.
- Existing split: `core/*` backend-neutral; `wayland/backend/*`, `compositor.rs`, `scene.rs`, `bar.rs`, `bindings.rs`, `config.rs`, `text/mod.rs`, `ui/*`, new untracked `cursor.rs` are Wayland-specific implementations; X11 `wm.rs`, `bar.rs`, `drw.rs`, `finder.rs`, `notification.rs`, `clipboard.rs`, `gl.rs`, `vk_render.rs`, `egl.rs` remain separate (some x11/UI files have small uncommitted edits for Wayland CPU icons).
- Uncommitted changes in rwm-bk (17 modified tracked + 1 untracked, diff stat 17 files, 686 insertions/231 deletions): main additions in `wayland/compositor.rs` (+187/−3: `Ui` integration, clipboard ownership, software cursor, motion dirty flag), `wayland/ui/mod.rs` (+154: `Ui` with Finder+Clipboard), `wayland/ui/canvas.rs` (+92 optimized blur & blending), `wayland/ui/finder.rs` (+44/−48 query bloom/pose), `wayland/ui/clipboard.rs` (+30/−31), `wayland/bar.rs` (+71/−13 battery cache/clock_text), `wayland/bindings.rs` (+60 middle button), `wayland/text/mod.rs` (+23 font fallback), `wayland/ui/shader.rs` (+13), `finder.rs` (+45/−38 CPU icon flag), minor edits in `Cargo.toml/lock`, `clipboard.rs`, `notification.rs`, `status.rs`, `backend/drm.rs`; untracked `wayland/cursor.rs` software cursor (Xcursor→premultiplied MemoryRenderBuffer).
- Phase docs `docs/wayland-phase0.md` … `wayland-phase8a.md`: core/DRM/scanout/XWayland/input/bar/UI status; worker lists remaining gaps: layer-shell, screencopy (Finder OCR deferred), SNI tray placeholder, notifications, audio/brightness D-Bus, multi-monitor FocusMon/TagMon deferred Phase 11, interactive move/resize/floating deferred, clipboard history cross-session, restart deferred, no single entry point yet (`main.rs` `Backend::{X11Gl,X11Vulkan,WaylandGl}` separate).
- Picom rule translation exists in `src/wayland/config.rs` per worker; prior phase docs detail default_rules from picom config (must verify against W09 authoritative config; no dependency on old mango path).

## Caveats

- This repo is earlier/alternative to `rwm-bk-2` (W08), which has many more untracked Wayland modules (tearing, effects, multi-monitor, tray_menu, screencopy, etc.); both are read-only evidence, no decision which to use.
- User changes must be preserved; no modifications made.
