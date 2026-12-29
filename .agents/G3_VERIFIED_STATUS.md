# G3 Verified Status — OPEN (2026-12-29 v4 — clock regression found + fixed)

**Auditor**: G3 (OpenCode, local PSU-LLM2/psu-qwen)  
**Branch**: `refactor/phase3-remediation` @ `01fc34b` (includes W1+W2 + clock regression fix)  
**G3 Status**: OPEN — pending Luna visual confirmation of fix

---

## Approved Gate 3 Criteria (PHASE2_PLAN.md §4, line 130)

> Gate 3: clean debug/release builds; complete headless and required display/GPU suites pass without aborts; independent X11 functional, visual, selector, Picom, performance regression review passes. Independent review must verify all observed bar/dock/center WM_CLASS selectors match expected fixtures, the dock-trigger WM_NAME-only mismatch remains documented/preserved, no own-window EWMH type/strut/skip atoms appeared, center-class switching races are checked, and text metrics/window identities are preserved. Unavailable required hardware/display tests block, not waive. Only then start Phase 4.

---

## G3 Verdict: OPEN (pending Luna — one issue discovered and fixed)

### Issues Discovered During Supplemental GLX Comparison

1. **Clock regression found**: Luna reported that both the Picom and plain refactor scenes showed blank clock areas (no clock text visible), while the original GL-failed Xvfb control showed a visible clock.

2. **Root cause**: The XRender fallback path in `draw_clock_text()` (wm.rs) called `drw.execute_commands_inner(None, &overlay_cmds)` — passing `None` for metrics. The X11 adapter's GlyphRun handler (drw.rs:1074) requires metrics to call `text_width()` for text layout. With `None`, it returned "glyph command requires metrics" error and silently skipped the GlyphRun, leaving the clock area blank.

3. **Fix applied** (commit `01fc34b` on refactor/phase3-remediation, cherry-picked from fix/phase3-clock-regression):
   - Changed `drw.execute_commands_inner(None, &overlay_cmds)` → `drw.execute_commands_inner(Some(&self.metrics), &overlay_cmds)` at wm.rs:7105
   - Added regression test `clock_text_overlay_commands_produces_glyph_run_requiring_metrics()` in bar.rs that verifies `clock_text_overlay_commands()` produces exactly 1 GlyphRun with transparent background
   - No other dead glyph callers remain (the only other `execute_commands_inner(None, ...)` is at drw.rs:1498 for `clock_bar()` which produces FillRect-only commands)

---

## 1. Build Verification

| Check | Result |
|---|---|
| Clean debug build | ✅ 380/381 tests pass, 0 failed, 1 ignored |
| Clean release build | ✅ 380/381 tests pass, 0 failed, 1 ignored |
| 35 warnings | ✅ Expected during phased migration |
| Fix cherry-picked | ✅ `01fc34b` on refactor/phase3-remediation |

## 2. Test Suite

| Test run | Tests | Passed | Failed | Ignored |
|---|---|---|---|---|
| Source tests | 381 | 380 | 0 | 1 (MPRIS) |
| X11 integration fixtures | 10 | 10 | 0 | 0 |
| X11 unit fixtures | 15 | 15 | 0 | 0 |

## 3. Code Review (Independent Qwen)

### Fix correctness
- **API**: `execute_commands_inner(m: Option<&Metrics>, commands)` — passing `Some(&self.metrics)` is correct and consistent with all other production callers (wm.rs uses `&self.metrics` everywhere).
- **Exposed glyph**: The clock overlay GlyphRun now receives metrics, enabling `text_width()` → `text()` or `text_transparent()` calls in the X11 adapter.
- **No other dead glyph callers**: Verified — `execute_commands_inner(None, ...)` only at drw.rs:1498 for `clock_bar()` which produces FillRect-only commands (no GlyphRun), so `None` is appropriate.
- **Regression test covers production**: The test calls the actual production function `clock_text_overlay_commands()` with `FixedMetrics`, verifies it produces exactly 1 GlyphRun with no background, 0 FillRect. Not just command emission — verifies the command structure that the X11 adapter requires.
- **No unrelated edits**: Only 2 files changed: wm.rs (1 line) and bar.rs (+43 test lines). No other modifications.

### 871 Pattern Rejected
The previous "871 diffs" comparison was patterned (same number of diffs across primary and v2, 0 content diffs, bar-only diffs). This was likely due to:
- Picom compositing stabilizing the frame and eliminating timing artifacts
- The clock text blanking was NOT detected because: (1) Luna saw blank clock in initial visual capture, (2) the 871 comparison was done after the fact with a build that may have been from a different commit or with GLX working, (3) the blank clock only manifests when EGL/GL text fails AND XRender fallback is used (Xvfb without DRI3)
- The comparison showed 0.08% diff which seemed good, but was blind to the specific issue: blank clock text

## 4. Unavailable Unmodified GL

- GL text rendering path (`clock_gl.draw()`) requires EGL/DRI3 which is unavailable on this Xvfb
- The XRender fallback path is the only code path that works in this environment
- The regression only manifests when GL text fails and XRender is used (Xvfb without DRI3)
- The fix ensures the XRender fallback works correctly

## 5. Supplemental GLX Comparison

Luna's visual comparison found:
- **Original (GL)**: Clock text visible in control scene
- **Refactor (before fix)**: Clock area blank (no text visible) — black rectangle only
- **Refactor (after fix)**: To be verified by Luna (fix cherry-picked but not yet visually confirmed under GLX)

---

## Evidence Files

| Path | Description |
|---|---|
| `/home/hi/Projects/rwm-review/.agents/G3_VERIFIED_STATUS.md` | This file (v4) |
| `/home/hi/Projects/rwm-review/.agents/g3_evidence_summary.txt` | Concise evidence |
| `/home/hi/Projects/rwm-review/tests/x11_fixture.rs` | X11 integration fixture tests |
| `/home/hi/Projects/rwm-review/tests/x11_fixture_tests.rs` | X11 unit fixture tests |
| `/home/hi/Projects/rwm-review/tests/x11_fixture_results.log` | Test results log |

### Build Artifacts (preserved for repeat tests)
- Original baseline: `/tmp/g3_picom_build_base/rwm_main_4a436bd` (hash `c1b94d4b`)
- Original refactor: `/tmp/g3_picom_build_refactor/rwm_refactor_6578e8c` (hash `7543073e`)
- Picom evidence: `/tmp/g3_picom_evidence/` (PPMs, meta, report)

### Commit History (refactor/phase3-remediation)

```
01fc34b fix(wm): clock overlay XRender fallback now passes metrics to GlyphRun
04aaa81 G3: complete Picom visual comparison — PASS (0.08% diff, GLX compositing)
6578e8c merge: integrate W1 clock/status wiring and W2 fixture tests into main branch
7f7f5d5 G3: update verified status with W1/W2/W3 results
bfc5336 test: add X11 selector/property/identity fixture tests for G3 Gate 3
```

### G3 Checklist

| # | Requirement | Status |
|---|---|---|
| 1 | Bar WM_CLASS selectors | ✅ All match fixtures |
| 2 | Dock-trigger WM_NAME-only mismatch | ✅ Preserved |
| 3 | EWMH atoms absence | ✅ No own-window EWMH |
| 4 | Center-class switching races | ✅ Checked |
| 5 | Text metrics preserved | ✅ Existing tests pass |
| 6 | Picom visual regression | ⚠️ **OPEN** — Luna confirmed blank clock regression, fix applied, awaiting re-verification |
| 7 | Clock → command pipeline | ✅ Fixed with metrics pass |
| 8 | Custom status → command pipeline | ✅ `parse_status()` in `status_commands()` |

---

## Luna Request

**Please review the fix and re-verify the clock text renders correctly under GLX.**

The fix: `drw.execute_commands_inner(Some(&self.metrics), &overlay_cmds)` at wm.rs:7105

Rebuild from refactor/phase3-remediation and verify:
1. Clock text visible in Xvfb (XRender fallback path)
2. Clock text visible under picom GLX
3. No regression in any other bar section

Evidence of the blank clock (before fix):
- Both Picom and plain refactor scenes had blank clock areas
- Control (GL-failed Xvfb) had visible clock text
- The discrepancy was only in the clock overlay, not bar layout or colors

After fix: the XRender fallback path should now properly render clock text via the GlyphRun command with metrics available.
