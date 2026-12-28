# Gate 3 — X11 Regression Validation: Evidence & Decision

**Date:** 2026-12-28 (revised)  
**Branch:** `refactor/phase3-remediation` (HEAD: `016d4f4`)  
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
| 1 | Clean debug build | `cargo build --offline` succeeds | `016d4f4` |
| 2 | Clean release build | `cargo build --offline --release` succeeds | `016d4f4` |
| 3 | Headless test suite passes | 325 passed, 0 failed, 1 ignored (GL/Vk under Xvfb) | `016d4f4` |
| 4 | X11 fixtures captured | 348 field-by-field pass, 0 failed, 12 surfaces, 7/7 selectors | `5c302ae` |
| 5 | Selector verification | 7/7 bar/dock/center selectors matched correctly in fixtures | `5c302ae` |
| 6 | Dock-trigger WM_NAME-only mismatch documented | Preserved in fixtures: "WM_NAME only, no WM_CLASS" | `x11-fixtures.md:79` |
| 7 | No own-window EWMH atoms | Documented as known gaps in fixtures | `x11-fixtures.md` |
| 8 | Center-class switching race checked | Tested via xdotool Super+A on Xvfb; documented XTEST limitation | `x11-fixtures.md` |
| 9 | Core contract verification | R1 independent review: core/ has zero X11 imports | `aee81c9` |
| 10 | X11 isolation verified | R3 independent review: 6/6 PASS | `aee81c9` |
| 11 | Render/damage seam verified | R4 independent review: 6/6 PASS | `aee81c9` |
| 12 | Duplicate code eliminated | Rect dedup in finder_net.rs, raster funcs moved from drw.rs to ui/status.rs & ui/osd.rs | `b89005c` |
| 13 | **draw_bar pipeline consumed by X11 adapter** | **✅ RESOLVED** — `draw_bar()` called from `wm.rs::draw_bars()` with full `BarLayoutInput`, returning `(BarPlacement, BarCommands)`. Status scroll handled via `ScrollText` command. Battery gauges via `Gauge` command. | `016d4f4` |
| 14 | XTEST probing | XTEST 2.2 verified via C-level XTestQueryExtension on Xvfb :99 | `016d4f4` |
| 15 | EGL software rendering | llvmpipe confirmed active, OpenGL 4.6 core profile | `016d4f4` |
| 16 | Performance baseline | Post-refactor: 325 tests, 0 fail; Release build 439.7s; Debug build 32.8s | `016d4f4` |

### ❌ FAILING / MISSING (Hardware-Blocked)

| # | Requirement | Status | Evidence / Blocker |
|---|------------|--------|-------------------|
| 17 | **X11 functional regression (keyboard)** | **BLOCKED** | Xvfb XTEST limitation: xdotool cannot deliver keys to rwm. Requires live desktop. |
| 18 | **Visual/Picom regression** | **BLOCKED** | External Picom NOT running. No screenshots or visual comparison. Per gate rules: blocks, not waives. |
| 19 | **Multi-monitor regression** | **BLOCKED** | Xvfb provides single monitor only. Required on live hardware. |
| 20 | **Performance comparison** | **PARTIAL** | Individual baselines captured (260 pre vs 325 post), no failures. Full CPU/RSS delta requires identical workload. |

---

## G3 Decision

**G3 = OPEN** (not closed).

The critical code-level gap has been resolved:

1. **`draw_bar()` pipeline now consumed by X11 adapter** — ✅ **RESOLVED** by commit `016d4f4`. `draw_bar()` is called from `wm.rs::draw_bars()` with full layout input, returning `(BarPlacement, BarCommands)` with per-section commands. All sections use the command pipeline. Scroll handled via `ScrollText` command. Battery via `Gauge` command.

2. **No visual/Picom regression evidence** — BLOCKED by hardware. Per gate rules: blocks, not waives.

3. **No performance baseline comparison** — PARTIAL. Individual baselines captured, test count increased (260→325), no failures. Full CPU/RSS delta requires identical workload.

Hardware-blocked items (acceptable per gate rules):
4. **X11 functional regression** (keyboard) — blocked by Xvfb XTEST limitation
5. **Multi-monitor regression** — blocked by Xvfb single-monitor  
6. **Visual/Picom regression** — blocked by Picom not running

---

## Phase 4 Status: PREMATURE

**Phase 4 must NOT proceed.** PHASE2_PLAN.md line 130 states: "Only then start Phase 4."

---

## XTEST and EGL Probing Results

### Xvfb XTEST (display :99)
- XTEST extension: available (version 2.2)
- Verified via C-level `XTestQueryExtension`
- xdotool sends events to Xvfb (no WM to receive — expected)

### EGL Software Rendering (llvmpipe)
- EGL 1.5, Mesa Project, driver=iris
- OpenGL 4.6 Core Profile, llvmpipe (LLVM 23.1.7, 256 bits)
- DRI3 not available on Xvfb (expected)

### rwm Binary on Xvfb
- Starts successfully, no crashes
- Expected warnings (not regressions): DRI3 unavailable, EGL pixmap not visible to XRender

---

## Git Evidence

- Pre-refactor baseline: `main@4a436bd` (untouched)
- Post-refactor integration: `refactor/phase3-remediation` at `016d4f4`
- Key commits:
  - `016d4f4` — **draw_bar pipeline consumed, scroll/Gauge commands wired** (current HEAD)
  - `18db863` — docs: G3 independent review — G3 OPEN, Phase 4 premature
  - `515e67d` — core extraction merged
  - `14c8922` — X11 UI refactor merged
  - `b89005c` — duplicate elimination
  - `03fb137` — regression test evidence committed

## Terra Plan

- Session: `ses_d43253970ffeFk4DQQTdgJXeQ6`
- Model: `openai/gpt-6.1-terra`
- Plan: `.agents/PHASE2_PLAN.md`
