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

## Phase 3 worktree results (2026-12-28)

### refactor/phase3-core (pure core extraction, `df4e9fc`)
- **Dev build:** success (22 warnings: unused re-exports expected during phased migration)
- **Headless Xvfb tests (`:99`):** 275 passed, 0 failed, 1 ignored ✅ (was 274/1 fail before defect fixes)
- **Defects fixed:** dwindle constants re-export, `split_for_drop` 3-arg → 2-arg, bindings count 57 → 83
- Release build in progress (background).

### refactor/phase3-fixtures (X11 fixture baseline, `59b556c`)
- **Dev build:** success ✅
- **Headless Xvfb tests (`:99`):** 260 passed, 0 failed, 1 ignored ✅ (matches baseline)
- Fixture check: 348 passed, 0 failed (--check mode)

### refactor/phase3-x11 (X11 UI refactor, `f2cdcea`)
- **Dev build:** success ✅
- **Headless Xvfb tests (`:99`):** 286 passed, 0 failed, 1 ignored ✅
- All X11 refactor changes pass tests (services migration, render contracts, bar model, hit regions).

## Prior documented evidence (from `/home/hi/llm-wiki`, not re-run in Phase 1)

- 2026-12-27 `cargo test --offline --quiet`: `288 passed, 0 failed, 1 ignored` after partial X11 policy parity trace; `cargo check` clean (`wiki/rwm/wayland-x11-policy-parity.md`; `raw/rwm/wayland-x11-policy-parity-2026-12-27.md`).
- 2026-12-27 prior Wayland reports (external dirs): `285 unit tests pass`; nested GTK popup/cursor/drag tests; fake SNI tray item registered; native DRM eDP-1/HDMI-A-1 startup runs (`wiki/rwm/wayland-compositor-completion.md` and linked raw notes). These refer to external work dirs, not this branch; not verified here.
- W08/W09 documented-vs-unverified distinctions: see `ARCHITECTURE.md` and `BLOCKERS.md` (multi-output on-screen, VT resume/hotplug, live DBusMenu refresh, game/Vulkan direct scanout, input-to-photon latency, effects mapping remain unverified).
- Phase 0 probe in `/home/hi/Projects/rwm-bk/docs/wayland-phase0.md` reported i915 capabilities and connectors (read-only source doc; not re-run).

## Phase 3.0 baseline (2026-12-28, branch `refactor/phase3-x11`, worktree `/home/hi/Projects/rwm-phase3`)

- **Fixed baseline test race (commit `c400e41`):** `gl`, `vk`, and `vk_render` tests used module-local locks while mutating process-global `gl_api::VULKAN_ACTIVE`, the Vulkan renderer singleton, and GL loader. Concurrent modules caused cross-dispatch into `vk_render::current_target` with a null surface (panic/abort) and flaky GPU test failures under real `DISPLAY=:0`. Added process-wide `gl_api::GPU_TEST_LOCK` shared by all three modules and an RAII `VulkanTestGuard` restoring EGL dispatch even on unwind.
- After fix:
  - `cargo build --offline`: **ok** (dev, 10.61 s).
  - `cargo build --release --offline`: **ok** (56.40 s warm; first full dependency build was interrupted externally by SIGTERM, retry succeeded).
  - `cargo test --offline --quiet` under isolated `Xvfb :99 -screen 0 1280x720x24` (`DISPLAY=:99`): **ok — 260 passed, 0 failed, 1 ignored** (0.59 s).
  - `DISPLAY=:0 cargo test --offline --quiet` (non-destructive GPU/XRender tests; no windows mapped): **ok — 260 passed, 0 failed, 1 ignored** (0.56 s); targeted `gl::tests` 6 passed, `vk_render::tests` 4 passed. Previous 4 failures/abort resolved as test race, not environment failure; no tests skipped.
- Baseline fixture capture and isolated Xvfb performance/surface evidence are delegated to W16 in worktree `rwm-p3-fixtures`; core extraction delegated to W17 in worktree `rwm-p3-core`.

## Phase 3.1–3.3 incremental refactor checks (2026-12-28, branch `refactor/phase3-x11`)

- Services extraction (`c46a697`): `src/services/{mod,mpris,sound,status,bridge}.rs`; compatibility re-exports preserve legacy paths; `rg` confirms no X11 references under `src/services`.
- Shared render/UI seams (`1158bf4`, `3417b65`, `dbb476f`, `e6218e3`, `676f7fa`, `f2cdcea`):
  - `cargo build --offline`: **ok** (clean dev build; no warnings after final title/clock edit).
  - `Xvfb :95 -screen 0 1280x720x24` + `DISPLAY=:95 cargo test --offline --quiet`: **ok — 286 passed, 0 failed, 1 ignored** (0.54 s) after tags/kb/title/clock adapters and shared hit-region tests; Mesa DRI3 warnings only on Xvfb, no failures/skips.
  - Independent isolated Xvfb run was used (not live `DISPLAY=:0`); no destructive desktop tests.
- `src/wm.rs` clipboard handling from W16 is not yet integrated/reviewed; W16 fixture script/baseline and W17 core extraction remain under review.
- Shared command tests cover exact order/geometry/colors/lpad/scheme values for tags, keyboard layout, title (launcher/icon/no-name) and clock chrome; `render::damage` tests cover Picom max expansion semantics; `render::effects` tests cover strength-6 expansion, glass parameter invalidation, stage ordering, and authoritative curves.

## Wayland popup grab integration — 428c62b onto 3f36f9a (2026-12-30)

- **Merge source:** `fix/wayland-popup-wire` tip `428c62b` (9 commits from common ancestor `6cd99fb`).
- **Commits applied:**
  - `b3cf1df` feat(wayland): add wl_seat popup grab protocol tests and outside-click dismissal
  - `3aec83a` feat(wayland): add full 6-check xdg_popup.grab validation
  - `11054f4` fix(wayland): remove broken configure_serial check from popup grab handler
  - `6d7b3ba` Add active seat provenance validation for xdg_popup.grab
  - `983d94d` fix(wayland): ensure button event delivery timing in popup grab tests and use real serial in protocol test
  - `ffe290f` fix(wayland): reject popup grab when press has no focus surface
  - `829eafa` fix(wayland): route pointer hits to mapped popups before tiles
  - `0d2163f` fix(wayland): keyboard focus transfer on xdg_popup.grab and cross-client isolation
  - `428c62b` fix(test): wait for mapped surface before injecting pointer events in popup grab test
- **Files changed:** `display.rs` (popup grab validation, pointer hit routing, popup placements, keyboard focus save/restore), `tests.rs` (wl_pointer/wl_keyboard wire infra), `tests/popup_wire.rs` (new, 810 lines).
- **Test results — 3 consecutive full suites (all green):**
  - Run 1: 491 passed, 0 failed, 1 ignored (1.89s)
  - Run 2: 491 passed, 0 failed, 1 ignored (1.98s)
  - Run 3: 491 passed, 0 failed, 1 ignored (2.10s)
  - Default (no wayland): 449 passed, 0 failed, 1 ignored (1.47s)
- **Popup wire tests — 12 passed, 0 failed:** `held_press_rejects_wrong_serial_and_accepts_valid_serial`, `cross_connection_serial_rejected_and_owner_still_accepted`, `own_press_on_second_connection_is_accepted`, `nonzero_serial_without_press_is_rejected`, `press_over_no_surface_does_not_share_grab_with_other_client`, `outside_motion_alone_does_not_dismiss_popup`, `keyboard_focus_transfers_to_popup_and_restores_on_dismiss`, `keyboard_focus_restores_on_parent_destroy`, `keyboard_target_transfers_with_popup_grab`, `cross_client_keyboard_isolation`, `outside_press_dismisses_popup_once_and_keeps_focus`, `press_inside_popup_is_delivered_to_popup_in_local_coordinates`.
- **Release build:** success (8m 27s, 48 warnings — pre-existing).
- **Old flake note (removed):** `test_popup_grab_dismiss_on_outside_click` from `829eafa` (2/3 failures, `dismissed: 0, events: 0`) has been replaced by the stable `outside_press_dismisses_popup_once_and_keeps_focus` test in `428c62b` which does not use the 2-second dispatch-before-grab pattern. The fix at `428c62b` ("wait for mapped surface before injecting pointer events") addresses the timing issue.
- **Known limitations:** No X11 interaction testing on Wayland build. No multi-seat testing. Keyboard focus restoration on grab end tested but not verified with live input.

## Strict gate

- X11 refactor validation (G2) is required before native Wayland/effects/optimization work; those gates remain blocked and no tests for them were started in Phase 1. Phase 3.0 baseline test race fixed; Phase 3 extraction/refactor/validation gate not yet complete.
