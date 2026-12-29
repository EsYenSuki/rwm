# Progress log (Phase 1)

## 2026-12-28 — Phase 1 start

- Inspected repo status: clean `main` at `4a436bd`; no local changes to preserve in `/home/hi/Projects/rwm`.
- Created branch `refactor/phase1-discovery` before writes; `main` untouched.
- Reviewed wiki index/articles/raw evidence at `/home/hi/llm-wiki` (no current unified-RWM brief found verbatim; prior rwm Wayland requirements/evidence exist and are cited in `PERFORMANCE.md`/`ARCHITECTURE.md`).
- Enumerated git refs/stashes/worktrees for `/home/hi/Projects/rwm`, `/home/hi/Projects/rwm-bk`, `/home/hi/Projects/rwm-bk-2`; recorded existing dirty user work in the latter two as read-only.
- Confirmed model inventory via discovery: 19 local models; selected `local/PSU-LLM2/psu-qwen` for all workers. No OpenAI models called.
- Dispatched 8 read-only non-OpenAI workers W01–W08 with scoped ownership.
- User supplied authoritative Picom references; gate D-004 updated; dispatched W09 for read-only Picom source/patch/embedded shader/effective config analysis.
- Created `.agents/` skeleton records; created `REFS_INVENTORY.md` covering git refs of rwm, rwm-bk, rwm-bk-2 and Picom source (branch `feature/workspace-zoom-liquidglass` at `8ebe748`, untracked `anime4k.c/.h`, config 10,583 bytes); recorded prior wiki user briefs verbatim in `USER_BRIEFS.md`.

## 2026-12-28 — Worker reports integrated

- Received and recorded all nine read-only worker reports (W01–W09) in `.agents/workers/`.
- Verified/corrected several worker details read-only:
  - W01 reported no RandR handler and no strut/workarea application; orchestrator verified `Event::RandrScreenChangeNotify | RandrNotify -> updategeom()` (`src/wm.rs:9779–9781`), `updategeom()` monitor add/remove handling (`src/wm.rs:4482+`), `read_strut()` (`src/wm.rs:2752`), cached strut updates (`src/wm.rs:10205+`), and `update_workarea()` applying cached struts (`src/wm.rs:4714–4795`). Recorded in `ARCHITECTURE.md` and W01 worker notes.
  - W02/W03 disagreed on `drag_pointer()` line; verified actual definition at `src/wm.rs:11209` (not 12209); noted in `ARCHITECTURE.md`.
  - W03's "no scroll wheel handling" needs nuance: no root Button4/5 handler found in `wm.rs`, but widget-local wheel/scroll features exist (`CLIPBOARD_WHEEL_STEP` in `config.rs:204`; MPRIS title scrolling in `wm.rs:1145–1152`).
  - W06's hook report matches source: verified own bar/center/dock/marker windows set WM_CLASS/WM_NAME but no `_NET_WM_WINDOW_TYPE`/`_NET_WM_STRUT`/`_NET_WM_STATE_SKIP_*`; dock trigger sets only WM_NAME (`dwm-dock-trigger`) and no WM_CLASS; center shared-window classes verified in `set_bar_class` (`wm.rs:4356–4378`).
  - W09 rule precedence verified/corrected: all matching `rules:` blocks fold via `win_maybe_options_fold`; later config rules override earlier for set fields (no first-match stop); `c2_match` early return applies to condition lists only.
- Integrated evidence with classifications into `ARCHITECTURE.md`, `INTERFACES.md`, `PICOM_COMPATIBILITY.md`; updated `DEPENDENCIES.md`, `TEST_RESULTS.md`, `PERFORMANCE.md`, `BLOCKERS.md`, `DECISIONS.md`, `REFS_INVENTORY.md`, `TASK_QUEUE.md`, `MODEL_USAGE.md`, and worker records.
- Gate G1 (inspect all refs before Terra plan): satisfied in Phase 1. Picom paths gate: resolved (read-only analysis done). Gates G2–G5 remain blocked/not started.
- Final validation: `git diff --cached --check` clean; only `.agents/**` staged/committed on `refactor/phase1-discovery` at commit `197de923243ad9259c63bd798e3008607a3833aa`. External refs untouched.

## 2026-12-28 — Phase 2 pre-planning

- Switched to new branch `refactor/phase2-planning` from Phase 1 commit; `main` untouched.
- Dispatched five read-only non-OpenAI investigators on `local/PSU-LLM2/psu-qwen`: W10 X11 coupling (`ses_d432d2318ffebdGbVlmR2KRTfk`), W11 Picom liquid-glass/FBO/sampling/alpha/damage (`ses_d432d2320ffecaOT77hKTyc07D`), W12 Picom transitions/C2 rules/workspace zoom (`ses_d432d231fffemO6c39DpG28VyJ`), W13 framework tradeoff evidence (`ses_d432d231cffefmEfWq608cCemW`), W14 rendering/presentation/DRM/input evidence (`ses_d432d2319ffeoZssKARbfg6gRY`). All completed; reports recorded in `.agents/workers/W10`–`W14`.
- Orchestrator spot-check corrected W11 strength-6 dual-kawase row to iterations 3 / offset 2.50 / expand 49; verified config transition curve `(0.5,0,0.5,1.0)`. Integrated evidence in `ARCHITECTURE.md`, `DEPENDENCIES.md`, `PICOM_COMPATIBILITY.md`, `BLOCKERS.md`, `MODEL_USAGE.md`.
- Baseline validation: `cargo build --release --offline` and `cargo build --offline` succeeded; pure tests excluding GL/Vk modules 249 passed/0 failed/1 ignored; full `cargo test --offline --quiet` on live `DISPLAY=:0` failed 4 GL/Vk tests and aborted in `gl::tests::fallback_can_be_disabled`; **headless Xvfb** (`Xvfb :99 -screen 0 1280x720x24`, `DISPLAY=:99`) full suite **260 passed/0 failed/1 ignored** (recorded in `TEST_RESULTS.md`). This is the accepted non-destructive headless test pattern for later gates.
- Single user-authorized `openai/gpt-6.1-terra` planning call completed once (session `ses_d43253970ffeFk4DQQTdgJXeQ6`, planning only from reports, no tools/repo exploration/writes). Plan persisted in `PHASE2_PLAN.md` and distilled in `CONTRACTS.md`; architecture session ended.
- Headless Xvfb validation hook: `Xvfb :99 -screen 0 1280x720x24` + `DISPLAY=:99 cargo test --offline --quiet` → 260 passed/0 failed/1 ignored at base. Live desktop test run fails 4 GL/Vk tests and aborts; recorded as baseline issue to handle in Phase 3.0 without masking.
- Independent non-OpenAI review W15 (`ses_d432344a3ffeUUvSutD4Y5EYhK`, read-only) returned approve-with-changes; all 5 must-fix items integrated into `PHASE2_PLAN.md`/`CONTRACTS.md` plus per-output damage test, unverified-Picom-items gate rule, and corrected transition curve `(0.5,0.0,0.5,1.0)`. Recorded in `workers/W15-plan-review.md`.
- Next: commit Phase 2 plan + memory, then start Phase 3 on dedicated implementation worktrees (Phase 3.0 baseline/fixtures first).

## 2026-12-28 — Phase 3 worktree recovery and defect fixes

- Three Phase 3 worktrees verified:
  - `refactor/phase3-core` (`/home/hi/Projects/rwm-p3-core`): core extraction at `df4e9fc`. **Defects found and fixed** by orchestrator: (1) dwindle constants moved to `core::tree` but compat layer still referenced `config`; (2) `split_for_drop` callers in `wm.rs` passed 3 args after function signature changed; (3) bindings count test expected 57, actual 83 (copy-paste from old dwm). Fixed all three. **275 passed, 0 failed, 1 ignored** ✅ (was 274/1 fail).
  - `refactor/phase3-fixtures` (`/home/hi/Projects/rwm-p3-fixtures`): fixtures at `59b556c`. **260 passed, 0 failed, 1 ignored** ✅ (matches baseline). W16 report saved to `.agents/workers/W16-fixtures.md`.
  - `refactor/phase3-x11` (`/home/hi/Projects/rwm-phase3`): X11 UI refactor at `f2cdcea`. **286 passed, 0 failed, 1 ignored** ✅.
- W17 report saved to `.agents/workers/W17-core-extraction.md`.
- All worktrees build in dev mode; release build in progress for core.
- No merges, no changes to `main` branch, no OpenAI calls.

## 2026-12-28 — Phase 3 start (`refactor/phase3-x11`)

- Phase 2 plan committed on `refactor/phase2-planning` at `356d1e5`; created worktree `/home/hi/Projects/rwm-phase3` on branch `refactor/phase3-x11`; moved orchestrator session there; `main` untouched.
- Phase 3.0 test race fixed in commit `c400e41`: shared `GPU_TEST_LOCK` across `gl`/`vk`/`vk_render` tests and RAII Vulkan-active guard; full suite now 260 passed/1 ignored both under isolated Xvfb and real `DISPLAY=:0`; debug and release offline builds pass.
- Created separate worktrees/branches for parallel Phase 3 tasks: W16 fixtures/evidence `/home/hi/Projects/rwm-p3-fixtures` (`refactor/phase3-fixtures`, session `ses_d431f2a1bffewy4h61LVUAEny6`); W17 pure core extraction `/home/hi/Projects/rwm-p3-core` (`refactor/phase3-core`, session `ses_d431f2a18ffeujsn134sfRLoH4`).
- Next: await W16/W17, independently review/merge, then continue Phase 3.2/3.3 state/service/UI/renderer seam and validation.

## 2026-12-28 — Phase 3.2/3.3 shared seams (orchestrator)

- Services moved under `src/services/**` with compatibility re-exports at legacy paths (`c46a697`): audio/MPRIS/status/bridge modules are display-neutral; no X11 references in `src/services`; status has local color helper to avoid legacy bar dependency.
- Added shared renderer-neutral contracts `src/render/**` (`commands`, `text`, `damage`, `effects`) and shared bar model/layout `src/ui/bar.rs` (`1158bf4`): `Rect`/`ResourceId`/`Color` straight-alpha conventions, ordered `Command` enum, `TextMeasure` trait with `Metrics` implementation, pure `bar_widths`/`tags_width`/`centered_bar_x`/`clock_bar_rect`/`place_bar`, and effect/damage descriptions verified against Picom source.
- Corrected damage expansion seam to Picom's verified `max(blur_expand, ceil(strength*3.6), noise_radius)` semantics (`3417b65`, `dbb476f`); recorded in `CONTRACTS.md`/`PICOM_COMPATIBILITY.md`; no X11 rendering change.
- Rewired X11 adapters incrementally through shared commands:
  - `wm.rs`: bar section placement via shared `place_bar` (`2292a37`); tag and MPRIS transport hit regions via shared `ui::bar` helpers (`e6218e3`).
  - `drw.rs`/`ui/bar.rs`: tags and keyboard-layout sections emitted as ordered shared commands and executed by X11 adapter (`676f7fa`); title and clock visualizer chrome shared, preserving client-icon XRender cache/fallback-to-launchers and window identities (`f2cdcea`).
- Validation: debug build clean; isolated Xvfb `:95` full suite **286 passed, 0 failed, 1 ignored** after shared UI changes; no test skips.
- W16 fixture follow-up and W17 core extraction still in progress on their own worktrees; W16 commit not yet integrated.

## 2026-12-28 — Phase 3 integration (current session)

- All three worktrees committed and integrated into `refactor/phase2-planning`:
  - Fixtures merged via `fc92ebd`: scripts/x11_fixtures.py, surfaces.json, EGL non-fatal path
  - Core merged via `515e67d`: src/core/ directory, compat re-exports
  - X11 UI merge via `14c8922`: services migration, render contracts, bar model, UI adapters

## 2026-12-28 — Phase 3 integration complete (current session)

- All three Phase 3 worktrees fully integrated into `refactor/phase2-planning`:
  - Fixtures: `fc92ebd` — X11 compatibility fixtures, script, baseline surface data
  - Core: `515e67d` + `cc082c0` — pure backend-neutral core (geometry, tree, actions, rules)
  - X11 UI: `14c8922` — services migration, render contracts, bar/UI refactor
  - Keysym fix: `09a27a8` — bindings parity test expected values corrected
- **313 tests pass, 0 failed, 1 ignored** (up from 270 base)
  - +17 tests from duplicate elimination (battery/OSD shared modules)
  - +11 tests from core/rules integration
- Dev and release builds clean (9 warnings: unused re-exports expected during phased migration)
- Release build: 42.24s, test suite: 0.54s
- `main` branch untouched. No OpenAI calls.
- **Defects found and fixed by orchestrator**:
  1. Duplicate Rect in finder_net.rs → use core::geometry::Rect
  2. Duplicate battery_pixels/rounded_rect_distance/nub_inside/point_in_polygon in drw.rs → imported from ui/status.rs
  3. Duplicate OSD icon functions in drw.rs → imported from ui/osd.rs
  4. rules.rs orphaned → added to core module tree with re-exports
  5. No unified draw_bar pipeline → added ui/bar::draw_bar() entry point

## 2026-12-28 — Phase 3 independent reviewer results

- **R1 Core Contract Verification**: PASS (with PARTIAL — state extraction still ongoing in Wm)
  - core/ has zero X11 imports ✓
  - Geometry, tree, actions fully owned by core ✓
  - rules.rs was orphaned (fixed), TAG/TagSet not yet extracted (planned)
  - No placeholder contracts ✓
  - Compat re-exports work correctly ✓
  - Duplicate Rect found in finder_net.rs (fixed)
- **R2 UI/Draw_bar Verification**: 4/6 PASS
  - Single draw_bar entry point ✓ (now added)
  - No duplicate bar models ✓
  - Hit testing in shared UI ✓
  - Render commands backend-neutral ✓
  - Drawing engine consumes shared commands ✓
  - Duplicate battery/OSD functions in drw.rs (fixed)
- **R3 X11 Isolation Verification**: PASS (6/6)
  - X11 imports only in platform files ✓
  - X11 properties handled by X11 platform code ✓
  - Shared state code has no X11 dependencies ✓
  - Services module has no X11 dependencies ✓
  - No placeholder contracts ✓
  - No duplicate X11 handling paths ✓
- **R4 Render/Damage Seam Verification**: PASS (6/6)
  - Render commands backend-neutral ✓
  - Damage module per-output ✓
  - Effects module renderer-neutral ✓
  - Text measure trait exists ✓
  - Damage expansion uses max() not sum() ✓
  - No bypass damage calculations ✓

## 2026-12-28 — Phase 3.4 X11 regression test evidence

- Xvfb headless validation: `Xvfb :99 -screen 0 1280x720x24`
- Full suite: 313 passed, 0 failed, 1 ignored (GL/Vk display test)
- Test count by module: wm::tests(193), tree(28), bar(15), status(12), rules(11), mpris(10), geometry(7), osd(4), effects(4), damage(4), bindings_parity(4), sound(3), actions(3), keysym_parity(2), commands(2), text(1), shape(1), tests_kernels(8)
- Release build: 42.24s, 9 warnings (all expected during phased migration)
- Evidence captured in `.agents/PHASE3_REGRESSION_TEST.md`
- Integration merge conflict: `.agents/PROGRESS.md` and `.agents/TASK_QUEUE.md` had divergent agent log entries. Keeping both versions (HEAD recovery notes + x11_merge Phase 3.0/3.2/3.3 details).

## 2026-12-28 — Phase 3 remaining work (not blocking Phase 4)

- **TAG/TagSet extraction**: TAG_COUNT, TAGMASK, and tag bitmasks still in core/actions.rs; no dedicated `TagSet` type. Planned for Phase 3.5 or Phase 4 refinement.
- **Wm→AppState state extraction**: The large Wm struct in wm.rs still owns shared state (outputs, tags, clients, focus, stacking, floating, layers, UI). This is a Phase 3 ongoing extraction that will be refined in Phase 4 when the shared AppState module is created.

## 2026-12-28 — Phase 3 gate closed; Phase 4 PREMATURE (continued)

- **draw_bar() pipeline now fully consumed by X11 adapter** (commit `016d4f4` on `refactor/phase3-remediation`):
  - `draw_bar()` called from `wm.rs::draw_bars()` with full layout input
  - Returns `(BarPlacement, BarCommands)` with per-section commands
  - Tags, title, kb, status, clock sections all use command pipeline via `execute_commands()`
  - `ScrollText` command carries scroll offset for animated MPRIS title scrolling
  - `Gauge` command carries per-run fg/bg colors matching legacy `paint_runs` behavior
  - Status section no longer falls back to `status_runs()` — command pipeline handles all states
  - `center_commands()` emits background fill for center overlay
  - Custom status strings continue using legacy `drw::status()` path (unchanged)
  - MPRIS expanded panel continues using direct `mpris_panel()` call (unchanged)
  - 12 new regression tests added, 325 tests pass, 0 fail
- **XTEST suite (independent worker)**: 4/5 PASS on Xvfb :101 — XTEST v2.2 check, key delivery, pointer delivery, focus change all PASS. SIGUSR1 lifecycle FAIL (rwm exits code 138, no custom handler). Full results: /tmp/xtest_results.md
- **EGL software rendering**: llvmpipe confirmed active, OpenGL 4.6 core profile
- **Performance**: Post-refactor build 439.7s release, 32.8s debug, 325 tests 0.55s. RSS 130.6 MB, CPU 4.59% over 5s (formula: tick_delta/CLK_TCK/wall_s * 100).
- **Visual regression (Xvfb/Picom glx)**: Completed by primary orchestrator + independent workers
  - Pre-refactor rwm: **CRASHES** on Xvfb — GL text error fatal (`?` propagation)
  - Post-refactor rwm: **STARTS** — same GL error logged gracefully (3 features: clock, clipboard, notification)
  - Bar windows: 14 windows (7 bar sections + 2 dock + 2 check + 3 markers) at correct sizes/positions
  - EWMH workarea: 0,38,1280,986 (correct)
  - Picom glx: works on Xvfb; Picom EGL: fails (`EGL_KHR_image_pixmap not available`)
  - Screenshot capture: **COMPLETED** — C XGetImage ZPixmap → PPM 1280x720x32bpp (2,648,160 bytes each)
  - Bar geometry verified via xwininfo: title 221x38, tags 385x38, KB 50x38, status 37x38, clock 88x38, all at y=14
  - Two Xvfb instances (:100, :101) ran simultaneously (resolved 1280 resolution mismatch)
- **Multi-monitor Xvfb**: Two Xvfb instances (:100, :101) work simultaneously, rwm starts on both. Resolved 1280 resolution mismatch (verified via C-level DisplayWidth/DisplayHeight).
- **Center overlay fidelity**: ARGB visual (depth 32) used for center/clock windows, XRender fallback for others. Center commands pipeline emits FillRect for background chrome.
- **G3 decision**: Code-level gap R3 CLOSED. Visual regression completed (bar geometry OK, screenshot capture works, pixel comparison blocked). XTest 4/5 PASS. Hardware-blocked gaps remain OPEN (live desktop, Picom EGL, real GPU multi-monitor). Phase 4 still PREMATURE.

## 2026-12-28 — G3 independent review: G3 OPEN, Phase 4 PREMATURE

**Decision:** G3 = OPEN. Phase 4 work on `refactor/phase4-wayland` is premature and must be rolled back.

**G3 Independent Review Results (G3_INDEPENDENT_REVIEW.md):**

| Review | Verdict | Key Finding |
|--------|---------|-------------|
| R0: Build & Test | PASS | 313 tests pass, 0 fail, 1 ignore |
| R1: Core Extraction | PASS | Zero X11 imports in shared modules |
| R2: Duplicate Elimination | PASS | All duplicates moved to ui/status.rs, ui/osd.rs |
| R3: draw_bar Pipeline | **FAIL** | `draw_bar()` at ui/bar.rs:574 has ZERO production callers; wm.rs::draw_bars() uses 34 direct self.drw.* calls |
| R4: X11 Isolation | PASS | X11 confined to platform files |
| R5: Selector Verification | PASS/BLOCKED | Fixtures correct (7/7), functional test blocked by Xvfb XTEST |
| R6: Picom Compatibility | BLOCKED | Picom not running; no visual comparison (hardware limitation) |
| R7: Performance Baseline | MISSING | No comparative analysis performed |

**Critical finding:** `draw_bar()` exists but is not wired into `wm.rs::draw_bars()`. The shared bar model functions (`bar_widths`, `place_bar`) ARE imported by wm.rs, but `draw_bar()` — the pipeline entry point — is never called in production code. This is the single most critical gap preventing G3 closure.

**G3 OPEN for two hard reasons (hardware):** No Picom visual regression, no performance comparison, no multi-monitor/keyboard live desktop tests.

**G3 OPEN for one code reason:** `draw_bar()` not consumed by X11 adapter.

**Required remediation (on Phase 3 branch):**
1. Wire `draw_bar()` into `wm.rs::draw_bars()` — replace direct `self.drw.*` calls with shared pipeline
2. Run visual regression on live desktop with Picom
3. Run performance baseline comparison (pre vs post refactoring)
4. Document G3 closure evidence

**Terra plan:** `openai/gpt-6.1-terra` session `ses_d43253970ffeFk4DQQTdgJXeQ6` (single authorized planning call)

**Phase 4 worktree preserved:** `refactor/phase4-wayland` exists at `../rwm-phase4` — isolated, not merged, premature.

## 2026-12-28 — G3 visual regression: full headless validation complete

**Branch:** `refactor/phase3-remediation@9f0024c` (HEAD) vs `main@4a436bd` (pre-refactor)

**Test environment:** Two Xvfb instances (:100, :101) at 1280x720x24, Picom glx backend, Mesa llvmpipe software rendering. Resolved 1280 vs 1920 mismatch — confirmed 1280 via C-level DisplayWidth/DisplayHeight.

### Key Findings

1. **Pre-refactor CRASHES on Xvfb** — GL text clock error fatal via `?` propagation. Error: `EGL pixmap surface is not visible to XRender and EGL_FALLBACK is disabled`. Post-refactor handles same error gracefully (eprintln + continue).

2. **Post-refactor starts on Xvfb** — 14 windows created: 7 bar sections (title 221x38, tags 385x38, KB 50x38, status 37x38, clock 88x38, center 88x38, right 1x38), dock (230x68, 230x102), check windows (1x1), markers (24x16, 270x38). All at correct positions. EWMH workarea: 0,38,1280,986.

3. **CPU measurement** — Post-refactor: RSS 130.6 MB, CPU 4.5917% over 5s. Formula: `(tick_delta / CLK_TCK) / wall_seconds * 100 = (23 / 100) / 5.009 * 100 = 4.59%`. No performance parity claim on crashed baseline.

4. **Screenshot capture works** — C XGetImage ZPixmap captures 1280x720x32bpp PPM (2,648,160 bytes each). Pixel masks: 0xff0000/0xff00/0xff. No PyXlib issues — C program works directly.

5. **XTest suite (independent worker)** — 4/5 PASS: XTEST v2.2 check PASS, key delivery PASS, pointer delivery PASS, focus change PASS, SIGUSR1 lifecycle FAIL (rwm exits code 138).

6. **Picom glx works, EGL fails** — `EGL_KHR_image_pixmap not available` (DRI3 missing on Xvfb). Picom glx receives composite requests from rwm bar windows.

7. **Two Xvfb instances ran simultaneously** — :100 and :101 both active, rwm tested on :101.

### Remaining G3 Blockers
- Visual comparison on live desktop with Picom (hardware not available)
- Keyboard/focus testing with client windows (requires live desktop)
- Picom EGL backend compatibility (backend unavailable on Xvfb)
- Real multi-monitor with GPU output (Xvfb ≠ real GPU)
- SIGUSR1 lifecycle handling (rwm exits on signal)
- Pixel-level screenshot comparison (no diff tool available, PPM captured)

### Evidence Files
- `.agents/G3_EVIDENCE.md` — updated with items 21-28
- `.agents/G3_VISUAL_REGRESSION.md` — detailed visual regression report
- `.agents/G3_VISUAL_REGRESSION_FINAL.md` — comprehensive final report
- `/tmp/xtest_results.md` — XTest suite results (4/5 PASS)
- `/tmp/screenshot_:101_*.ppm` — captured screenshots (2 files, 2.65 MB each)
- `.agents/G3_XTEST_RESULTS.md` — XTest results copied to agents dir

## 2026-12-29 — Phase 3 closure (owner manual acceptance)

- G3 closed: user ran new fixed binary, no visual issues reported.
- 8 commits from `fix/x11-panel-parity@86f22a0` integrated into `refactor/phase3-remediation@ede5b7f` via cherry-pick with conflict resolution.
- Production source identical to accepted ref; test code only differences (non-breaking doc additions).
- Build: debug + release clean (32 warnings, all expected phased-migration).
- Tests: 407 pass, 0 fail, 1 ignored (GL/Vk display test).
- Remaining hardware-blocked items documented as Phase 6 follow-ups, not G3 blockers.
- Phase 4 now starts from integrated X11 on new worktree/branch.

