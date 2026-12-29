# Procedural decisions and policy gates (Phase 1) + Phase 2 architecture adoption

Phase 1 entries record user policy constraints/procedural actions only. Phase 2 entries record adoption of the single authorized Terra planning response.

## D-001 — Dedicated branch, preserve user work

- Created `refactor/phase1-discovery` from `4a436bd` with `git switch -c` before any file was written.
- `main` remains at `4a436bd`; no edits to `main`.
- Existing repos with user changes (`/home/hi/Projects/rwm-bk`, `/home/hi/Projects/rwm-bk-2`) were inspected read-only and not modified. `/home/hi/Projects/picom` and authoritative config were inspected read-only and not modified.
- All Phase 1 worker investigations are read-only. Future independent writes must use separate branches/worktrees.

## D-002 — Phase 1 boundary

- Only `.agents/` records are written/committed on `refactor/phase1-discovery`.
- No architecture decisions, refactoring, implementation, builds, or tests that alter code in Phase 1.

## D-003 — Strict gate order (user constraint)

1. Inspect all refs before Terra plan. **Satisfied in Phase 1:** all repo/external/authoritative refs inspected read-only; worker evidence integrated; no Terra plan produced.
2. X11 refactor and validation before native Wayland, effects, optimization. **Not started/blocked:** gate 1 complete, awaiting next explicit gated instruction; G2 must precede G3–G5.
3. One shared core/UI/draw_bar/config; external Picom stays X11. Constraint recorded; no architecture decision/validation performed in Phase 1.

No work may cross a later gate before the preceding gate is satisfied.

## D-004 — Picom references gate

- Initially recorded as pending user confirmation for Picom source/patches/config/shaders paths.
- During Phase 1 the user supplied authoritative values:
  - `PICOM_SOURCE_PATH=/home/hi/Projects/picom`
  - `PICOM_CONFIG_PATH=/home/hi/.config/AnDWM/scripts/picom.conf`
  - `SHADER_PATH=none` (shaders embedded in picom patch/source)
  - `OPTIONAL_REFERENCE_PATHS=none`
- Gate status updated: **resolved** — W09 completed read-only analysis and evidence is integrated in `PICOM_COMPATIBILITY.md`/`ARCHITECTURE.md`.
- External references must not be changed; verified untouched in Phase 1.

## D-005 — Model policy (user constraint)

- Use non-OpenAI coordinated workers. Preferred local model: `local/PSU-LLM2/psu-qwen`; fallback `opencode/deepseek-v4.1-flash-free` or another confirmed cheap non-OpenAI model.
- No OpenAI API/model calls from this Phase 1 session from this point forward.
- Initial bootstrap for policy handoff was attributed by the parent brief to `openai/gpt-6.3-astra`; recorded in `MODEL_USAGE.md` without fabricating token/cost data.

## D-006 — Orchestrator verification of worker evidence

- Read-only spot-checks were performed on worker claims that conflicted with each other or with source (`wm.rs` RandR/strut handlers, `drag_pointer` location, scroll-wheel scope, dock-trigger class property, Picom rule-order semantics).
- Corrections were recorded in `ARCHITECTURE.md`, `PICOM_COMPATIBILITY.md`, and affected `workers/W*.md` files; no source edits or architecture decisions resulted.

## D-007 — Adopt Terra Phase 2 plan (single OpenAI invocation)

- In Phase 2, after closing W09 partial audits with W11/W12 and collecting framework/rendering tradeoff evidence with W13/W14, the orchestrator invoked `openai/gpt-6.1-terra` exactly once (session `ses_d43253970ffeFk4DQQTdgJXeQ6`) with concise investigation reports only. Terra was instructed not to explore the repo, call tools, write docs, perform operations, or implement anything.
- Terra returned the architecture/contracts/state-rendering/migration-DAG/acceptance-gate plan persisted in `PHASE2_PLAN.md` and distilled in `CONTRACTS.md`.
- Architectural decisions adopted: one Rust repository/application with shared core/config/actions/UI/`draw_bar`/render-command layer; module layout `core/config/ui/render/services/platform/{x11,wayland}/app` initially inside existing crate with compatibility re-exports; Smithay 0.7.x + calloop for native Wayland (exact revision pinned after build/capability review); GLES as initial native compositor renderer with renderer-neutral command boundary allowing later Vulkan; preserve existing X11 XRender/EGL/GL/Vulkan paths and existing X11 event loop in Phase 3; external Wayland trees reconstruction evidence only, no wholesale import; strict Phase 3→4→5→6 gate order; external Picom remains X11-only and untouched.
- Implemented work must proceed under the common protocol: read memory/contracts, separate ownership/branch/worktree, debug/release builds/tests, independent review/fixes/regressions, stage commit/memory update; never merge `main`.
- **Architect session ended** after response. No further OpenAI calls unless the user-authorized genuine-escalation rule is met (attempted resolution + independent non-OpenAI review + concise report).

## D-008 — Phase 2 plan review and gate handling

- Independent non-OpenAI review of `PHASE2_PLAN.md`/`CONTRACTS.md` is dispatched as W15; findings will be integrated before Phase 3 implementation begins.
- Gate order remains absolute: Phase 3 validation must pass before Phase 4, Phase 4 before Phase 5, Phase 5 before Phase 6. Unavailable required hardware/display evidence blocks a gate rather than waiving it.
- Baseline error handling: full test crash on live `DISPLAY=:0` must be diagnosed/environment-gated or fixed without masking; Xvfb headless full suite verified 260 pass/1 ignored; display/GPU suite remains a required separate gate component where hardware is available.

## D-009 — Phase 3 baseline test race fixed; no gate waiver

- Root cause of the live-display GL/Vulkan failures/abort was a cross-module test race on process-global GPU state (`gl_api::VULKAN_ACTIVE`, Vulkan renderer singleton, GL loader): `gl` and `vk_render` used module-local mutexes. Fixed with shared `gl_api::GPU_TEST_LOCK` and RAII Vulkan-active restoration (`c400e41`); full suite passes under Xvfb and real display without skips.
- Phase 3 work uses dedicated branches/worktrees with disjoint ownership (orchestrator `refactor/phase3-x11`; W16 fixtures `refactor/phase3-fixtures`; W17 core `refactor/phase3-core`). Worker commits require independent/orchestrator review before integration; never merge `main`.
- Gate 3 remains open until extraction, isolated X11 fixtures/performance baseline, external Picom compatibility capture, and independent regression review pass. Live hardware Picom/performance baselines must not disturb the live desktop; use isolated sessions/authorization where required and record gaps honestly.

## D-011 — Phase 3 owner manual acceptance and gate closure (2026-12-29)

- User confirmed running new fixed binary and did not see any visual issues on live X11 desktop.
- 8 commits from `fix/x11-panel-parity@86f22a0` cherry-picked into `refactor/phase3-remediation`:
  MPRIS cell backgrounds, fullscreen bar hide, playback toggle, glyph codepoints, status height fix, scroll offset, artwork rendering, scrolling color/fill/knob popup flickering.
- Build clean (debug/release), 407 tests pass, 0 fail, 1 ignored.
- G3 closed for X11 integration. Remaining items documented as hardware-blocked/deferred to Phase 6 follow-ups.
- No retroactive fabrication: no pixel comparison claims, no hardware performance measurements, no VM screenshots.
- Production source diff `86f22a0..ede5b7f` confirms identical production code; only test doc comments differ.
- Supersedes previous gate instruction requiring independent Picom visual regression for Phase 3 closure.
- Detailed record: `.agents/PHASE3_CLOSURE.md`

## D-012 — Phase 4.1 Smithay baseline + session management + protocol tests

- Implemented Smithay 0.7.1 + calloop 0.14 Wayland backend under `refactor/phase4-wayland`.
- Platform module at D-012 time: `src/platform/mod.rs` (Platform trait, PlatformEvent, ScrollAxis), `src/platform/wayland/{mod,display,event}.rs`, `src/platform/x11.rs`. The no-op `Platform` trait, `PlatformEvent`, `PlatformInstance`, and `platform/x11.rs` were removed in the D-014 review fixes; `platform/mod.rs` now only holds `Backend` and `parse_backend`.
- `RwmState::new_with_globals()` registers compositor, shm, xdg-shell v1, output, xdg-output-v1 (z-prefixed), seat, subcompositor globals.
- `WaylandDisplay` manages socket creation, `dispatch_clients()` + `flush_clients()` (both required for roundtrip), event source via `BorrowedFd` → `calloop::generic::Generic<OwnedFd>`.
- `commit()` handler delegates to server-side xdg-toplevel processing (no longer empty).
- `client_compositor_state()` uses `RwmClientData` key instead of panicking.
- `new_toplevel()` sends initial configure with `Activated` state.
- Feature gate: `default = ["x11"]`, `wayland = ["dep:smithay", ...]`. Feature-off build succeeds. Release build with `--features wayland` succeeds.
- Integration tests: real socketpair + concurrent server/client threads with registry roundtrip. The 413 count was an early-4.1 snapshot and is not a current figure; current counts are recorded in D-014.
- MPRIS test fix: canonicalize temp dir base for percent-encoded file URL resolution.
- Three commits: Cargo.toml gate → platform module → tests+MPRIS fix.

## D-013 — Phase 4.1 completion and 4.2 start (PSU Haiku takeover)

- Paused uncommitted Qwen/DeepSeek work was preserved and committed in scoped commits: `7ddc460` (real listening socket accept → insert_client, retained calloop dispatch/flush, shutdown), `28b24e5` (order-independent `--backend`/`--vulkan` CLI; Wayland rejects `--vulkan` as hybrid UI not implemented and rejects startup commands before any X connection), `72c3b6a` (real-client lifecycle test).
- 4.2 start: `0ffa908` adds backend-neutral `core::workspace::Workspace` (membership, focus with fallback, layout over opaque LeafIds). `12f82fc` wires it into Wayland `new_toplevel`/`toplevel_destroyed` with reflow sending configures only on size/activation change; real-client test covers half-width reflow, activation, and full-size reflow after destroy.
- Not done: seat keyboard/pointer focus (activation state only), output discovery, DRM/KMS, XWayland, and any Vulkan hybrid bar. Focus is not yet delivered to seat input.
- Verification: offline `--locked` debug tests default (425) and `--features wayland` (429), release default (425) and wayland (429); release runs recorded in `/home/hi/.cache/rwm-p4/logs`. Builds used private HOME/TMPDIR/target under `/home/hi/.cache/rwm-p4` because `/tmp` tmpfs was full. No host display, Xvfb, or signals.

## D-010 — Phase 3 shared UI/render seams and Picom damage semantics

- Added renderer-neutral `render` contracts and `ui` bar model/layout, then rewired X11 adapters one component at a time (tags, keyboard layout, title, clock visualizer chrome) while preserving Xft metrics, clipping, caches, XRender picture paths, and window identities. Shared commands carry no native handles; `GlyphRun` retains `lpad`/background semantics so X11 output stays pixel-identical.
- Picom spot-check of `backend/gl/blur.c:1507–1513` showed intermediate blur/glass region expansion is `max(blur_expand, ceil(strength*3.6), noise_radius)`, not a sum. The shared `DamageExpansion::total_padding` seam and tests were corrected accordingly; contract/Picom compatibility docs updated (`3417b65`, `dbb476f`).
- W16 fixture follow-up and W17 core extraction remain isolated on their own branches/worktrees; only reviewed changes are integrated into `refactor/phase3-x11`. Gate 3 remains open pending fixture accuracy, release build, Picom/performance evidence, and independent review.

## D-014 — Phase 4.2 review fixes: runtime safety, shared focus policy, fixed output

- **Output:** the Wayland compositor exposes one fixed virtual output (`OUTPUT_W`/`OUTPUT_H` = 1920x1080). There is no EDID, connector, or mode discovery until the DRM/KMS hardware phase; nothing in 4.2 reads real output hardware.
- **Lifecycle diagnostics:** `LifecycleTracker` keeps exact counters that change only on real transitions (`sync_mapping` fires on a mapped-state change, not on every commit). Its event history is bounded to the most recent `EVENT_HISTORY` (256) entries.
- **Loop errors:** the display retains only the first fatal error from a calloop callback; later errors are dropped. Transient I/O (`WouldBlock`, `Interrupted`, `ConnectionAborted`) is not recorded. The loop stops promptly on a fatal error and the runtime propagates it.
- **Tests:** every client runs on a detached worker through `run_clients_on_loop`, which arms an in-loop calloop timer as the deadline and reads results with `recv_timeout`. Stalled workers are abandoned, never joined. A negative test (`test_stalled_client_is_abandoned_at_loop_deadline`) checks that a hung client is cut off at the deadline. The stop test uses the same in-loop timer, which removes the earlier race with `run()` startup.
- **Shared focus decision:** `core::policy::choose_focus(current, ordered)` is the one pure selection rule. It keeps `current` while eligible, else takes the first eligible candidate in stacking order, with no allocation. X11 `ensure_sel` calls it with `clients` order (newest first, raised windows moved to the front), filtered to the monitor, eligible = not pip-wallpaper and visible. Wayland `Workspace` uses it for unmap fallback over its recency stack. This replaces `should_keep_current_selection`, which is removed.
- **Focus rules:** mapping a member already present is a no-op (no focus steal, no layout change). Adoption of a new member focuses it. Explicit `focus()` moves focus. Fullscreen `focusstack` keeps its separate code path.
- **Not done:** X11 `ensure_sel` is covered by the shared pure tests, not by a live X11 test (no Xvfb or host display allowed). Wayland workspace does not yet separate layout leaves from the stack structurally; the stack is a separate field, and that is all for now.
- **Platform stubs:** removed the no-op `Platform` trait layer and `platform/x11.rs` (dead code; the X11 backend runs through `wm.rs`).
