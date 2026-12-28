# Test results

## Phase 1 (this branch)

- Static evidence collection only in Phase 1 commit `197de92`: read-only source inspection by W01–W09 and orchestrator spot-checks; no source changes.

## Pre-Phase 2 / Phase 3 baseline attempt (2026-12-28, no source changes)

- `cargo build --release --offline` on `refactor/phase2-planning` base `197de92`: **success** (finished optimized release in 4m06s).
- `cargo test --offline --quiet` full suite: **failed/incomplete** — 261 tests; `gl::tests::egl_surface_is_visible_to_xrender`, `vk_render::tests::bloom_scissor_matches_unrestricted_pixels`, `vk_render::tests::vulkan_icon_into_bloom_fbo`, `vk_render::tests::vulkan_quad_texture_and_bloom` failed; `gl::tests::fallback_can_be_disabled` panicked at `src/vk_render.rs:709` (`null reference produced`) and aborted process with SIGABRT. No source changes; likely environment/display/GPU-dependent, cannot claim baseline all-green.
- `cargo test --offline --quiet -- --skip gl::tests --skip vk_render::tests --skip vk::tests`: **ok — 249 passed, 0 failed, 1 ignored, 11 filtered out** (0.51 s). This is the pure/non-GL/Vk baseline subset.
- **Headless Xvfb full baseline (verified):** under `Xvfb :99 -screen 0 1280x720x24`, `DISPLAY=:99 cargo test --offline --quiet` → **ok — 260 passed, 0 failed, 1 ignored** (0.57 s). Xvfb lacks DRI3 so Mesa emits warnings, but tests pass. This identifies a reliable non-destructive headless test harness for Phase 3 validation; real-display run is not required and should not disturb live desktop.
- `cargo build --offline` debug build succeeded (10.65 s); `cargo test --no-run --offline` compiled test binary successfully.
- No code edits in this pass; no optimization/refactor validation gate claimed yet.

## Prior documented evidence (from `/home/hi/llm-wiki`, not re-run in Phase 1)

- 2026-12-27 `cargo test --offline --quiet`: `288 passed, 0 failed, 1 ignored` after partial X11 policy parity trace; `cargo check` clean (`wiki/rwm/wayland-x11-policy-parity.md`; `raw/rwm/wayland-x11-policy-parity-2026-12-27.md`).
- 2026-12-27 prior Wayland reports (external dirs): `285 unit tests pass`; nested GTK popup/cursor/drag tests; fake SNI tray item registered; native DRM eDP-1/HDMI-A-1 startup runs (`wiki/rwm/wayland-compositor-completion.md` and linked raw notes). These refer to external work dirs, not this branch; not verified here.
- W08/W09 documented-vs-unverified distinctions: see `ARCHITECTURE.md` and `BLOCKERS.md` (multi-output on-screen, VT resume/hotplug, live DBusMenu refresh, game/Vulkan direct scanout, input-to-photon latency, effects mapping remain unverified).
- Phase 0 probe in `/home/hi/Projects/rwm-bk/docs/wayland-phase0.md` reported i915 capabilities and connectors (read-only source doc; not re-run).

## Strict gate

- X11 refactor validation (G2) is required before native Wayland/effects/optimization work; those gates remain blocked and no tests for them were started in Phase 1.
