# W10 — X11 refactor coupling audit (Phase 2 pre-planning)

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d432d2318ffebdGbVlmR2KRTfk`
- Mode: read-only; no writes/builds/tests
- Scope: `/home/hi/Projects/rwm` current X11 baseline
- Status: completed; evidence for Phase 2 plan / Phase 3 sequencing (no architecture decision by worker)

## Evidence summary

- **Entanglement hub**: `src/wm.rs` imports/touches all other modules (`wm.rs:56–67`); `Wm` embeds X11 connection/Drw/clock GL/dock Drw/Finder/Clipboard/Notification/libtinput/tray and bar/UI caches (`wm.rs:976`, `1087–1235`).
- **X11 coupling**: `drw.rs` directly uses `x11::xlib`, `x11::xrender`, `x11::xft` (`drw.rs:12–19`), owns Display/pixmaps/pictures (`drw.rs:253`, `285–292`, `337–346`); bar drawing functions `tags()` (`1099`), `title()` (`1131`), `kb()` (`1174`), `status()` (`1194`), `status_runs()` (`1202`), `paint_runs()` (`1231`); `wm.rs` owns X connections/windows/events/XRender; `dock.rs`/`clock.rs` hold X11 `Window`/surface handles.
- **Rendering**: `gl.rs` EGL/X11 pixmap presentation plus GL font/bloom; `egl.rs` EGL bindings; `vk.rs` `OnceLock<VkCore>` and DRI3 zero-copy presentation; `vk_render.rs` render pass. `wm.rs` owns `clock_gl`, `Finder`/`Clipboard`/`Notification` GL surfaces.
- **Native threads/resources**: PipeWire thread in `sound.rs:67`; D-Bus MPRIS thread (`mpris.rs:116–121`); notification zbus connection/service (`notification.rs:24`, `238`); libinput context/FD in `wm.rs:163`, `1231–1232`; clipboard capture threads (`clipboard.rs:1543+`); global statics `OnceLock<VkCore>` (`vk.rs:50`), `SHUTDOWN_REQUESTED` (`main.rs:56`), `WARNED` (`drw.rs:377`); `RefCell` single-thread assumption widespread.
- **Already platform-neutral / pure logic**:
  - `tree.rs` (`Rect`, `Gaps`, `Node`, `layout`, `insert`, `resize_tiled`, edge/corner zones, `split_for_drop`, `append`, tests `tree.rs:1121`).
  - `config.rs` compile-time constants (`1–303`); `keys.rs` key/action types (`12–108`) and binding table; `finder_math.rs`; `finder_search.rs` ranking; `clipboard.rs` `rounded_coverage()` (`838`) and data types `Item`/`Card`; `mpris.rs` `Snapshot`/`current_progress()` (`26`, `90`); `status.rs` data/`runs()` (`15–65`, `105`); `text.rs` `Op`/`TextOps` (`35–45`) though `Fontset`/`Fnt`/`walk()` are Xft-bound; `simd.rs` kernels; `icon.rs` decode; `rwm_bridge` JSON messages.
  - Bar measurement helpers: `bar.rs` `Metrics` (`65`), `textw()`, `status_width()`, `status_runs_width()`, width cache `71`; pure hit testing in `tree.rs::resize_edges`/`edge_zones`/`corner_zone_rows`.
- **Existing tests**: 30+ `#[cfg(test)]` modules across 16 files. Offline/pure candidates: `tree.rs`, `finder_math.rs`, `finder_search.rs`, `text.rs`, `status.rs`, `mpris.rs`, `clipboard.rs`, `simd.rs`, `icon.rs`, `sound.rs`, `dock.rs`, `finder_net.rs`, plus GL/Vk tests (may need display/GPU; baseline run currently show failures in `gl::tests::egl_surface_is_visible_to_xrender`, `vk_render::tests::bloom_scissor_matches_unrestricted_pixels`, `vk_render::tests::vulkan_icon_into_bloom_fbo`, `vk_render::tests::vulkan_quad_texture_and_bloom` and panic/abort in `gl::tests::fallback_can_be_disabled` on this run). X11-dependent tests in `wm.rs:13536`, `drw.rs:2360`, `notification.rs:3444`, `finder.rs:3570`.
- **Performance-sensitive paths**: `BAR_TICK` 16 ms (`wm.rs:90`), `Drw::resize` grow-caching (`drw.rs:329`), text width cache max 512 (`bar.rs:71`), IPC drains via `try_recv`, libinput dispatch guard, Vulkan zero-copy presentation.
- **Suggested extraction layers (evidence only)**: L1 pure types/logic (`tree.rs`, constants/actions, status/mpris/text Op, finder math, clipboard data) → L2 platform abstraction needed for `drw`/`Metrics`/fonts/EGL/Vulkan presentation → L3 decompose `Wm` native X11 resources/windows and existing UI surfaces while preserving bar tick/measurement/hit-test behavior.

## Orchestrator notes

- Worker evidence is read-only and advisory for planning; no code changed.
- Baseline `cargo test --offline --quiet` was run separately by orchestrator and failed to complete (see `../TEST_RESULTS.md`); this audit did not run tests.
