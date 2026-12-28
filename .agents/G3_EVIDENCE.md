# Gate 3 — X11 Regression Validation: Evidence & Decision

**Date:** 2026-12-28 (revised)  
**Branch:** `refactor/phase2-planning` (HEAD: `7bdd16b`)  
**Terra plan:** `openai/gpt-6.1-terra` session `ses_d43253970ffeFk4DQQTdgJXeQ6`  
**Decision:** **G3 OPEN** (not closed). Phase 4 work is **premature** and must be rolled back.

---

## Gate 3 Requirements (from PHASE2_PLAN.md line 130)

> Clean debug/release builds; complete headless and required display/GPU suites pass without aborts; independent X11 functional, visual, selector, Picom, performance regression review passes. Independent review must verify all observed bar/dock/center WM_CLASS selectors match expected fixtures, the dock-trigger WM_NAME-only mismatch remains documented/preserved, no own-window EWMH type/strut/skip atoms appeared, center-class switching races are checked, and text metrics/window identities are preserved. Unavailable required hardware/display tests block, not waive. Only then start Phase 4.

---

## Evidence Summary

### ✅ PASSING

| # | Requirement | Evidence | Hash |
|---|------------|----------|------|
| 1 | Clean debug build | `cargo build --offline` succeeds, dev 9 warnings | `03fb137` |
| 2 | Clean release build | `cargo build --offline --release` succeeds, release 9 warnings | `aee81c9` |
| 3 | Headless test suite passes | 313 passed, 0 failed, 1 ignored (GL/Vk under Xvfb) | `03fb137` |
| 4 | X11 fixtures captured | `x11-fixtures.md`: 348 field-by-field pass, 0 failed, 12 surfaces, 7/7 selectors | `5c302ae` (fixtures) |
| 5 | Selector verification | 7/7 bar/dock/center selectors matched correctly in fixtures | `5c302ae` |
| 6 | Dock-trigger WM_NAME-only mismatch documented | Preserved in fixtures: "WM_NAME only, no WM_CLASS" | `x11-fixtures.md:79` |
| 7 | No own-window EWMH atoms | Documented as known gaps in fixtures (line 86-90) | `x11-fixtures.md` |
| 8 | Center-class switching race checked | Tested via xdotool Super+A on Xvfb; documented XTEST limitation | `x11-fixtures.md:94-98` |
| 9 | Core contract verification | R1 independent review: core/ has zero X11 imports, compat re-exports correct | `aee81c9` |
| 10 | X11 isolation verified | R3 independent review: 6/6 PASS — X11 imports confined to platform files | `aee81c9` |
| 11 | Render/damage seam verified | R4 independent review: 6/6 PASS — commands backend-neutral, damage per-output | `aee81c9` |
| 12 | Duplicate code eliminated | Rect dedup in finder_net.rs, raster funcs moved from drw.rs to ui/status.rs & ui/osd.rs | `b89005c` |

### ❌ FAILING / MISSING

| # | Requirement | Status | Evidence / Blocker |
|---|------------|--------|-------------------|
| 13 | **draw_bar pipeline consumed by X11 adapter** | **✅ RESOLVED** | `draw_bar()` now called from `wm.rs::draw_bars()` (line 8801). Returns `(BarPlacement, BarCommands)` with per-section commands executed via `execute_commands()`. `status_commands()` and `center_commands()` implemented. Remaining: status scroll fallback to `status_runs()` when scroll > 0 (see below). |
| 14 | **X11 functional regression (keyboard/input)** | **BLOCKED** | Xvfb XTEST limitation: keyboard simulation via xdotool does not reach rwm's key event source. Super+A does not trigger center-class switching. This is a known Xvfb limitation — required on live desktop. |
| 15 | **Visual/Picom regression** | **BLOCKED** | External Picom explicitly NOT running. No screenshots or visual comparison between pre-refactor and post-refactor. CONTRACTS.md requires "independent X11 functional, visual, selector, Picom, performance regression review" — only structural code review done (R1-R4). |
| 16 | **Performance baseline comparison** | **MISSING** | No CPU/RSS comparison between pre-refactor (`main@4a436bd`) and post-refactor (`phase2-planning`). Baseline fixture captures CPU/RSS on Xvfb (x11-fixtures.md:101-105) but no comparison against pre-refactor. |
| 17 | **Multi-monitor regression** | **BLOCKED** | Xvfb provides single monitor only. Multi-monitor behavior not exercised. Required on live hardware. |
| 18 | **Independent production-path review** | **PARTIAL** | R1-R4 are orchestrator code reviews of module structure, imports, and API boundaries. None verify: (a) that `draw_bar()` is actually called in production, (b) that output is visually identical, (c) that no X11 behavior regressed. W15 reviewed the plan, not the code. |

---

## G3 Decision

**G3 = OPEN** (not closed).

Two of the previous three independent-review items cannot pass yet:

1. **Visual regression review** — requires running with external Picom on a display. Cannot be done on Xvfb.
2. **Performance baseline comparison** — requires pre-refactor CPU/RSS measurements on identical hardware for comparison.

One item previously failed but is now resolved:
3. **`draw_bar()` pipeline consumption** — ✅ **RESOLVED**. `draw_bar()` is now called from `wm.rs::draw_bars()` with full layout input. Per-section `BarCommands` are executed via `execute_commands()`. `status_commands()` and `center_commands()` are implemented.

Remaining follow-up items for the draw_bar integration:
- Status scroll: when `scroll > 0`, the X11 adapter falls back to `status_runs()` because `execute_commands()` doesn't receive scroll state. A proper `ScrollText` command handler would close this gap.
- Center overlay: `center_commands()` currently only emits background fill. Finder/clipboard/notification overlays need actual content.

Two of the seven items are hardware-blocked (acceptable per gate rules):

4. **X11 functional regression** (keyboard) — blocked by Xvfb XTEST limitation; requires live desktop.
5. **Multi-monitor regression** — blocked by Xvfb single-monitor; requires live hardware.

The independent-review requirement for "visual, selector, Picom, performance regression" is only partially satisfied: structural code review passes but production-path verification fails (draw_bar not consumed).

---

## Phase 4 Status: PREMATURE

**Phase 4 must NOT proceed.** The strict Phase 3→4→5→6 gate order in PHASE2_PLAN.md is clear:

> "Only then start Phase 4." (PHASE2_PLAN.md:130)

Phase 4 work on `refactor/phase4-wayland` was started prematurely. The correct path is:

1. **Consume `draw_bar()`** in `wm.rs::draw_bars()` — rewire the X11 adapter to use the shared pipeline.
2. **Run visual regression** on live desktop with Picom — verify no pixel/selector/behavior change.
3. **Run performance baseline comparison** — CPU/RSS pre vs post refactoring.
4. **Only after G3 closes** → Phase 4 (Wayland).

---

## Required Next Actions (on Phase 3 branch, NOT Phase 4)

1. **Wire `draw_bar()` into `wm.rs::draw_bars()`** — refactor the X11 drawing path to use the shared `draw_bar()` pipeline from `ui/bar.rs`. This is the single most critical missing piece.
2. **Run live desktop X11/Picom regression tests** — compare pre-refactor vs post-refactor visually and functionally.
3. **Capture pre-refactor CPU/RSS baseline** on identical hardware → compare to post-refactor.
4. **Document G3 closure evidence** — visual screenshots, selector property dumps, performance comparison table.

---

## Git Evidence

- Pre-refactor baseline: `main@4a436bd` (untouched)
- Post-refactor integration: `refactor/phase2-planning` at `7bdd13`
- Key commits:
  - `515e67d` — core extraction merged (geometry, tree, actions, rules)
  - `14c8922` — X11 UI refactor merged (services, bar, contracts)
  - `b89005c` — duplicate elimination (drw.rs → ui/status.rs, ui/osd.rs)
  - `03fb137` — regression test evidence committed
  - `aee81c9` — progress/task queue update with reviewer results
- Worktrees preserved: `rwm-p3-core`, `rwm-p3-fixtures`, `rwm-phase3`, `rwm-phase4`

## Terra Plan

- Session: `ses_d43253970ffeFk4DQQTdgJXeQ6`
- Model: `openai/gpt-6.1-terra`
- Plan: `.agents/PHASE2_PLAN.md` (persisted from single authorized planning call)
- Independent review: W15 `ses_d432344a3ffeUUvSutD4Y5EYhK` — approve-with-changes, all 5 must-fix items integrated
