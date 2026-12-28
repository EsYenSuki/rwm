# Independent G3 Code Review — refactor/phase2-planning

**Reviewer:** Independent orchestrator code review (non-OpenAI, `local/PSU-LLM2/psu-qwen`)  
**Date:** 2026-12-28  
**Scope:** Verify all G3 claims against actual code on `refactor/phase2-planning` at HEAD `7bdd16b`  
**Branch:** `refactor/phase2-planning` (33 commits ahead of `main@4a436bd`)  
**Comparison baseline:** `main@4a436bd` (untouched pre-refactor)

---

## Review Scope per PHASE2_PLAN.md Gate 3

Gate 3 requires: "clean debug/release builds; complete headless and required display/GPU suites pass without aborts; independent X11 functional, visual, selector, Picom, performance regression review passes. Independent review must verify all observed bar/dock/center WM_CLASS selectors match expected fixtures, the dock-trigger WM_NAME-only mismatch remains documented/preserved, no own-window EWMH type/strut/skip atoms appeared, center-class switching races are checked, and text metrics/window identities are preserved."

I reviewed the following areas against the actual code:

---

## R0: Build & Test Verification

| Check | Result | Evidence |
|-------|--------|----------|
| Debug build | ✅ PASS | `cargo build --offline` succeeds |
| Release build | ✅ PASS | `cargo build --offline --release` succeeds |
| Headless tests | ✅ 313/313 pass, 0 fail, 1 ignore | `DISPLAY=:99 cargo test --offline --quiet` |
| Release build time | ✅ ~4m00s | Consistent with pre-refactor baseline |
| No aborts | ✅ PASS | No crashes, no panics in test output |

## R1: Core Extraction Verification (Module Isolation)

| Check | Result | Evidence |
|-------|--------|----------|
| core/ has zero X11 imports | ✅ PASS | `grep -r "x11rb\|x11::xlib" src/core/` = 0 matches |
| services/ has zero X11 imports | ✅ PASS | `grep -r "x11rb\|x11::xlib" src/services/` = 0 matches |
| config/ has zero X11 imports | ✅ PASS | No X11 imports in config/ |
| bar/ has zero X11 imports | ✅ PASS | No X11 imports in bar/ |
| rules.rs integrated | ✅ PASS | `core/mod.rs: pub mod rules;` + re-exports of Metadata, Condition, Rule, Trigger |
| Compat re-exports correct | ✅ PASS | `keys.rs` re-exports work; bindings parity tests pass |

**Verdict: PASS** — Core module tree is clean of platform dependencies.

## R2: Duplicate Elimination Verification

| Check | Result | Evidence |
|-------|--------|----------|
| Rect dedup in finder_net.rs | ✅ PASS | `use crate::core::geometry::Rect` (line 22), no duplicate struct |
| Battery pixels moved | ✅ PASS | `src/drw.rs:1364` calls `crate::ui::status::battery_pixels()` (no definition in drw.rs) |
| Rounded rect distance moved | ✅ PASS | `nub_inside`, `point_in_polygon` in drw.rs are test code calling `crate::ui::status::*` |
| OSD icon functions moved | ✅ PASS | drw.rs lines 1514, 1526, 1533 call `crate::ui::osd::fill_pixels()` and `crate::ui::osd::icon_pixels()` |
| rules.rs was orphaned → fixed | ✅ PASS | Now in core/mod.rs with re-exports, 11 tests pass |

**Verdict: PASS** — All duplicate functions have been moved to shared modules and callers reference them via `crate::ui::*` imports.

## R3: draw_bar Pipeline Verification

| Check | Result | Evidence |
|-------|--------|----------|
| `draw_bar()` function exists | ✅ PASS | Defined at `src/ui/bar.rs:574` with correct signature |
| `draw_bar()` consumed in production | ❌ **FAIL** | `grep -rn "draw_bar(" src/` = 0 production callers |
| `draw_bars()` in wm.rs uses draw_bar | ❌ **FAIL** | `wm.rs::draw_bars()` makes 34 direct `self.drw.*` calls (tags, title, kb, clock, osd) |
| `ui::bar` imports in wm.rs | ⚠️ PARTIAL | Imports `bar_widths`, `place_bar`, `tags_width`, `BarLayoutInput`, `BarWidths`, `BarWidthsInput` — NOT `draw_bar` |

**Critical Finding:** The `draw_bar()` function exists as a standalone function in `ui/bar.rs` but is **never called in any production code path**. The X11 adapter's `draw_bars()` method (line 8742 of wm.rs) still does all bar drawing directly through `self.drw.*` calls — it does not call `draw_bar()`.

This violates the contract stated in PHASE2_PLAN.md line 59:
> "One bar model and `draw_bar` pipeline: measure → layout → emit commands and hit regions. Tags, title, keyboard/status runs, clock, and interactive segments share the same computed layout."

**Partial compliance:** The shared bar model functions (`bar_widths`, `place_bar`, `tags_width`) ARE imported and used by wm.rs. But the `draw_bar()` entry point — the actual "measure → layout → emit commands" pipeline — is NOT wired into the X11 adapter.

**Verdict: FAIL** — `draw_bar()` exists but has zero production consumers. The shared bar model exists but the X11 adapter does not use it.

## R4: X11 Isolation Verification

| Check | Result | Evidence |
|-------|--------|----------|
| X11 imports confined to platform files | ✅ PASS | All X11 imports are in drw.rs, wm.rs (which is the X11 adapter), egl.rs, vk.rs |
| X11 properties handled by X11 code | ✅ PASS | WM_CLASS, WM_NAME, strut handling all in X11 adapter code |
| Shared state has no X11 deps | ✅ PASS | core/, services/, config/ have zero X11 imports |

**Verdict: PASS** — X11 is properly isolated to platform adapter files.

## R5: X11 Selector/Property Verification (from fixtures)

| Check | Result | Evidence |
|-------|--------|----------|
| 12 rwm-owned surfaces captured | ✅ PASS | x11-fixtures.md: table of 12 windows |
| 7/7 selectors matched correctly | ✅ PASS | bar_sections, bar_clock, mpris_marker, finder_marker, dock_trigger, dock_panel, dock_icons |
| Dock-trigger WM_NAME-only mismatch | ✅ PRESERVED | "WM_NAME only, no WM_CLASS" — documented, not "fixed" |
| No own-window EWMH atoms | ✅ VERIFIED | Documented as known gaps (no _NET_WM_WINDOW_TYPE, _NET_WM_STRUT, etc.) |
| Center-class switching races | ⚠️ BLOCKED | Tested on Xvfb but XTEST limitation prevents keyboard from reaching rwm |

**Verdict: PASS (structural), BLOCKED (functional)** — Fixtures capture and verify selectors correctly. Functional keyboard test blocked by Xvfb XTEST limitation.

## R6: Picom Compatibility

| Check | Result | Evidence |
|-------|--------|----------|
| External Picom untouched | ✅ PASS | No Picom files modified |
| Picom-visible rendering tested | ❌ **BLOCKED** | Picom NOT running during tests. No visual/screenshot comparison. |

**Verdict: BLOCKED** — Per PHASE2_PLAN.md gate rules: "Unavailable required hardware/display tests block, not waive." This is a hardware/display limitation, not a waiver.

## R7: Performance Baseline Comparison

| Check | Result | Evidence |
|-------|--------|----------|
| Pre-refactor CPU/RSS captured | ✅ PASS | x11-fixtures.md captures CPU/RSS on Xvfb |
| Post-refactor CPU/RSS captured | ✅ PASS | Same fixture script runs on integrated branch |
| **Comparison performed** | ❌ **MISSING** | No diff table, no delta analysis |

**Verdict: MISSING** — Individual baselines exist but the comparative analysis (the actual regression test) has not been performed.

---

## Summary Table

| Review | Verdict | Key Issue |
|--------|---------|-----------|
| R0: Build & Test | PASS | 313 tests pass |
| R1: Core Extraction | PASS | Zero X11 imports in shared modules |
| R2: Duplicate Elimination | PASS | All duplicates moved, callers use crate::ui::* |
| R3: draw_bar Pipeline | **FAIL** | `draw_bar()` has 0 production callers; X11 adapter uses direct `self.drw.*` calls (34 calls) |
| R4: X11 Isolation | PASS | X11 confined to platform files |
| R5: Selector Verification | PASS/BLOCKED | Fixtures correct; functional keyboard test blocked |
| R6: Picom Compatibility | BLOCKED | Picom not running; no visual comparison |
| R7: Performance Baseline | MISSING | No comparative analysis |

---

## G3 Decision

**G3 = OPEN.**

### Justification

Three of the seven Gate 3 requirements cannot pass yet:

1. **`draw_bar()` pipeline not consumed by X11 adapter** — FAIL (not a hardware limitation, a code gap). The shared bar model functions are imported but `draw_bar()` — the actual pipeline entry point — is never called.

2. **No visual/Picom regression evidence** — BLOCKED by hardware. Requires live desktop with Picom. Per gate rules: blocks, not waives.

3. **No performance baseline comparison** — MISSING. Individual baselines captured but comparative analysis not performed.

### Phase 4 Status: PREMATURE

**Phase 4 must NOT proceed.** PHASE2_PLAN.md line 130 states: "Only then start Phase 4."

G3 is not closed. The phase4 worktree (`refactor/phase4-wayland`) exists in isolation and should be preserved but NOT merged.

### Required Remediation (on Phase 3 branch)

1. **Wire `draw_bar()` into `wm.rs::draw_bars()`** — Replace the 34 direct `self.drw.*` calls with a single `draw_bar()` call that returns (placement, commands), then consume those commands in the X11 drawing path.

2. **Run visual regression on live desktop** — Compare pre-refactor vs post-refactor with Picom running. Document screenshots and selector property diffs.

3. **Run performance comparison** — CPU/RSS baseline table comparing pre vs post refactoring.

4. **Document G3 closure evidence** — Update this review with PASS results after remediation.
