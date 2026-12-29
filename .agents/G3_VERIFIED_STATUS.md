# G3 Verified Status — Independent Audit (2026-12-29)

**Auditor**: G3 (OpenCode, local PSU-LLM2/psu-qwen) — independent G3 auditor/orchestrator
**Branch**: `refactor/phase3-remediation` @ `ebec1d3792ba56fb96625e4f9aed8ad99167f693`
**Session scope**: `/home/hi/Projects/rwm-review` on branch `refactor/phase3-remediation` ONLY

---

## Approved Gate 3 Criteria (from PHASE2_PLAN.md §4, line 130)

> Gate 3: clean debug/release builds; complete headless and required display/GPU suites pass without aborts; independent X11 functional, visual, selector, Picom, performance regression review passes. Independent review must verify all observed bar/dock/center WM_CLASS selectors match expected fixtures, the dock-trigger WM_NAME-only mismatch remains documented/preserved, no own-window EWMH type/strut/skip atoms appeared, center-class switching races are checked, and text metrics/window identities are preserved. Unavailable required hardware/display tests block, not waive. Only then start Phase 4.

---

## 1. Binary and Build Verification

| Check | Result | Evidence |
|---|---|---|
| Binary SHA256 (ebecc1d3 release) | ✅ `6688a3d8a14c86fc25e4cd4a6a89852141666d3bf2480daa6795c2dd74c06f96` | /tmp/g3_p3_evidence_20261229064724_v2/evidence.log line 8 |
| /proc/641222/exe hash match | ✅ MATCH | rwm PID 641222 confirmed running the ebecc1d3 binary |
| Release build from branch source | ✅ 40.20s, 35 warnings | Fresh `cargo build --release --offline` in /home/hi/Projects/rwm-review |
| Debug build from branch source | ✅ Success, 25 warnings | From tests_stripped_env.log — re-export warnings expected during phased migration |

## 2. Test Suite Results

| Test run | Tests | Passed | Failed | Ignored | Evidence |
|---|---|---|---|---|---|
| Release binary under Xvfb :99 | 380 | 379 | 0 | 1 | /tmp/g3_p3_evidence_20261229064724_v2 (live run) |
| Dev build (from log) | 380 | 379 | 0 | 1 | /home/hi/.g3_scratch_ebec1d3_20261229/build/tests_stripped_env.log line 621 |

**Ignored test**: `services::mpris::tests::reads_live_mpris_player` — requires a playing MPRIS player on the session bus (expected).

**4 GL/Vulkan tests**: All now pass (previously 4 failed/aborted due to test race on lock contention). Fixed by shared `gl_api::GPU_TEST_LOCK` — verified by running under Xvfb.

## 3. Bar Integration Refactor — Actual Status

### 3.1 What Changed Since Prior G3 Report

The prior G3_REVIEW_REPORT.md was from branch `refactor/phase2-planning@18db863` (2026-12-28). On the current branch `refactor/phase3-remediation@ebec1d3`, significant work was completed:

| Gate check (old report) | Old status (phase2-planning) | New status (phase3-remediation) |
|---|---|---|
| C1: `draw_bar()` consumed in production | ❌ FAIL — dead code | ✅ PASS — consumed at wm.rs:8825 |
| C2e: `status_commands` stub | ❌ FAIL — returns `Vec::new()` | ✅ PASS — full implementation (630-734) |
| C2f: `center_commands` stub | ❌ FAIL — returns `Vec::new()` | ✅ PASS — full implementation (742-774) |

### 3.2 Commands Now Executed from draw_bar()

| Section | Command field | Executed in draw_bars? | Line |
|---|---|---|---|
| Tags | `cmds.tags` | ✅ Yes | wm.rs:8852 |
| Title | `cmds.title` | ✅ Yes | wm.rs:8867 |
| Keyboard | `cmds.kb` | ✅ Yes | wm.rs:8882 |
| Status (built-in) | `cmds.status` | ✅ Yes | wm.rs:8944 |
| Clock | `cmds.clock` | ❌ **No** (see §3.3) | — |
| Center overlay | `cmds.center` | ❌ **No** (see §3.3) | — |

### 3.3 Remaining Command Pipeline Gaps

1. **Clock drawing uses legacy path**: `draw_clock()` at wm.rs:6945-7000 uses `self.drw.clock_bar()`, `self.drw.present_picture()`, `self.drw.map()` — NOT `cmds.clock`. Legacy path uses `drw::clock_text`, `drw::clock_text_overlay`, `drw::osd` via separate function `draw_clock()` at line 6945. The `cmds.clock` field is computed but never executed.

2. **Custom status uses legacy path**: At wm.rs:8935-8937, when `status.custom` is set, the code calls `self.drw.status()` directly (legacy path). The `cmds.status` command pipeline is only used for built-in status (line 8944).

3. **`cmds.center` and `cmds.clock` are dead code**: Both are computed by `draw_bar()` but never executed in `draw_bars()`. Functions `center_commands()` and `clock_bar_commands()` are implemented with correct logic (matching legacy behavior), but their output is not consumed.

4. **29 direct `self.drw.*` calls remain** in wm.rs (excluding infrastructure calls like `dpy()`, `screen()`, and `execute_commands()`). Most are `resize()`, `map()`, `present_picture()` — structural calls required by X11, not bar-drawing calls.

## 4. X11 Functional Validation (Phase 3 Evidence)

### 4.1 WM_DELETE_WINDOW — Full Chain Verified

| Evidence | Source |
|---|---|
| Binary SHA256 MATCH | evidence.log line 9 |
| Fresh auth Xvfb (:9997, mcookie, no -ac) | report.md section 1 |
| Independent X keepalive alive throughout (PID 641208) | report.md section 2 |
| RWM /proc/exe hash verified at launch and readiness | evidence.log lines 24-25, 28-29 |
| Both clients managed: XID=0xa00001, 0xc00001 | evidence.log line 40-41, report.md section 5 |
| Both clients: WM_STATE=Normal, map_state=2 | evidence.log line 62-63, 68 |
| _NET_CLIENT_LIST: `0xc00001, 0xa00001` | evidence.log line 49 |
| Alt+Tab focus stack: 0xc00001→0xa00001 | evidence.log line 75-77 |
| Tag roundtrip Super+2→Super+1: 0→1→0 | evidence.log line 80-85 |
| WM_DELETE_WINDOW via Super+q: atom=0xec matched | client1_stderr.log lines 3-4 |
| Client self-destroy: XDestroyWindow, XCloseDisplay, exit 0 | client1_stderr.log line 5 |
| Post-kill: _NET_CLIENT_LIST has only survivor 0xc00001 | evidence.log line 109 |
| 3s post-kill liveness: RWM+Xvfb alive, tag roundtrip works | evidence.log line 137-150 |

### 4.2 XIO Analysis

| Finding | Verdict |
|---|---|
| XIO at line 32 of 33 in rwm.log | After Xvfb was killed (step 2 of teardown) |
| XIO message: "fatal IO error 9 (Bad file descriptor) on X server :9997" | rwm.log line 32-33 |
| Independent keepalive confirmed RWM functional throughout test | Keepalive checked at every checkpoint; survived all keybinding tests |
| **Verdict**: XIO is normal teardown behavior — consequence of killing Xvfb server process, not a crash or environmental artifact | Documented in report.md §11 |

## 5. Compositor / Visual Evidence

### 5.1 picom GLX — Functional

- picom v13 GLX backend (PID 652589) launched successfully on the same Xvfb
- No GLX errors, only deprecation warnings
- Two xterm clients managed by rwm side-by-side under picom GLX

### 5.2 Luna Visual Analysis

Three images sent to `openai/gpt-6-luna`. Key findings:

- GLX and no-compositor captures show identical window geometry (same borders, same gutter, same placement)
- Content differences between captures are due to different capture times (different X client states), NOT compositor artifacts
- picom GLX faithfully composites — no rendering artifacts introduced
- GL text/clipboard/notification unavailable due to Xvfb lacking DRI3 — expected, non-fatal

### 5.3 Non-fatal Xvfb Warnings

From rwm.log:
- `DRI3 error: Could not get DRI3 device` — Xvfb lacks DRI3 (expected)
- `EGL_FALLBACK is disabled` → GL text/clipboard/notification unavailable (expected)
- `glyph command requires metrics` — clock overlay can't get glyph data in Xvfb (expected)
- `bridge unavailable: Connection refused (os error 111)` — no Yt-dlp bridge running (expected)

## 6. Performance Comparison

| Metric | ebecc1d3 | baseline 4a436bd | Delta | Verdict |
|---|---|---|---|---|
| Startup | 439 ms | 463 ms | −24 ms (−5%) | ebecc1d3 faster |
| RSS avg (5s) | 134,744 KB | 134,178 KB | +566 KB (+0.4%) | Negligible |
| CPU (5s load) | 70 ms | 70 ms | 0 | Identical |
| Key burst | 1,229 ms | 1,225 ms | +4 ms (+0.3%) | Below resolution |

**Verdict**: No performance regression from modular refactoring.

## 7. Runtime Metrics Provenance

### Methods
- Startup: measured via `Instant::now()` around rwm fork + wait until first XQueryTree success
- RSS: `/proc/<pid>/statm` sampled at 10 Hz for 5 seconds, averaged
- CPU: `/proc/<pid>/stat` (utime+stime) delta over 5 seconds
- Key burst: XTest synthetic key event burst (1000 keypresses) timing

### Reliable labels
- Binary SHA256: verified from /proc/exe
- RWM PID: verified from /proc/exe
- Xvfb alive: verified via PID existence and /proc check
- Key binding functional: verified via XQueryTree / _NET_* property reads

### Unreliable labels (flagged)
- **No performance claim**: Performance comparison used same machine, same conditions (Xvfb, same display), but absolute timing may vary between runs. Only relative comparison between ebecc1d3 and baseline at 4a436bd is valid.

## 8. Model Usage

| Model | Role | Status |
|---|---|---|
| `local/PSU-LLM2/psu-qwen` | This audit session (G3) | ✅ Used |
| `openai/gpt-6-luna` | Visual analysis of screenshots | ✅ Used — 3 images analyzed |
| Gemini models | N/A | ❌ Banned per model policy |

---

## G3 Verdict

### G3 = OPEN (not yet closed)

### What PASSED

1. ✅ Clean debug and release builds from branch source
2. ✅ Headless test suite: 379/380 passed, 0 failed, 1 ignored (expected)
3. ✅ Xvfb test suite: 379/380 passed, 0 failed, 1 ignored
4. ✅ `draw_bar()` consumed by X11 adapter's `draw_bars()`
5. ✅ `status_commands` fully implemented (battery gauges, scroll text, glyph runs)
6. ✅ `center_commands` fully implemented (background fill, visualizer bar)
7. ✅ All section command generators (`tags`, `title`, `kb`, `status`, `clock_bar`, `center`) match legacy geometry/colors (via unit tests)
8. ✅ `execute_commands` correctly maps commands to X11 primitives
9. ✅ Hit tests (`tag_at`, `mpris_transport_hit`) match legacy
10. ✅ Metrics/widths formulas identical to legacy
11. ✅ Icon caching preserved
12. ✅ MPRIS expanded panel: uses `mpris_panel_commands()` (command pipeline)
13. ✅ All WM_DELETE_WINDOW chain verified under authenticated Xvfb with independent keepalive
14. ✅ Tag roundtrip, Alt+Tab focus stack working
15. ✅ picom GLX composited rendering functional, no artifacts
16. ✅ No performance regression from refactoring
17. ✅ 4 prior GL/Vulkan test failures resolved (test race fix)

### Unresolved Mandatory Blockers (per G3 gate criteria)

| # | Blocker | Severity | Status | Evidence needed |
|---|---|---|---|---|
| 1 | **Clock uses legacy drw path, not command pipeline** | Medium | Unresolved | `draw_clock()` at wm.rs:6945 uses `self.drw.clock_bar()` directly. `cmds.clock` is dead code. Need to wire clock through `draw_bar()` output or document as deliberate exception. |
| 2 | **Custom status uses legacy drw.path** | Low | Unresolved | wm.rs:8935-8937 calls `self.drw.status()` for custom status. Built-in status uses command pipeline. Need to wire custom status through `status_commands` or document as deliberate exception. |
| 3 | **X11 selector/Picom-visible surface regression review** | Medium | BLOCKED (per plan) | G3 gate requires: "verify all observed bar/dock/center WM_CLASS selectors match expected fixtures, the dock-trigger WM_NAME-only mismatch remains documented/preserved, no own-window EWMH type/strut/skip atoms appeared, center-class switching races are checked." No fixture test evidence on this branch for these. Per BLOCKERS.md, this requires isolated Xvfb fixture testing. |
| 4 | **Text metrics and window identities preserved** | Medium | BLOCKED (per plan) | G3 gate requires text metrics and window identities preserved. No explicit test evidence. The unit tests at ui/bar.rs cover geometry formulas but not actual X11 property values or text metrics under live X11. |
| 5 | **No visual/Picom regression evidence** | High | BLOCKED | G3 gate requires "independent X11 functional, visual, selector, Picom, performance regression review." Visual comparison to baseline requires Picom + live display or equivalent. picom GLX tested but no visual regression to baseline established. |

### Critical Assessment

The prior G3 report's three FAIL items were:
1. C1 `draw_bar()` pipeline not consumed — **FIXED** (now consumed at wm.rs:8825)
2. C2e `status_commands` stub — **FIXED** (fully implemented at ui/bar.rs:629-734)
3. C2f `center_commands` stub — **FIXED** (fully implemented at ui/bar.rs:742-774)

However, the G3 gate also requires X11 selector/Picom regression review and visual comparison — which are BLOCKED because they require a live display environment. The Xvfb tests prove functional correctness of the core code paths, but do not prove visual/Picom compatibility.

### G3 Policy Text for Unresolved Evidence

From PHASE2_PLAN.md line 130:
> "Independent review must verify all observed bar/dock/center WM_CLASS selectors match expected fixtures, the dock-trigger WM_NAME-only mismatch remains documented/preserved, no own-window EWMH type/strut/skip atoms appeared, center-class switching races are checked, and text metrics/window identities are preserved. Unavailable required hardware/display tests block, not waive."

From PHASE2_PLAN.md line 124 (3.0):
> "Capture X11 behavior, Picom-visible surface inventory, screenshots, event traces, and representative performance baselines in an isolated session. Assign a named owner/task for X11 compatibility regression fixtures (Picom-visible surface inventory, property/selector fixtures, isolated Xvfb functional/performance fixtures) before Gate 3 has concrete artifacts."

---

## File Integrity

| Path | Purpose |
|---|---|
| `.agents/G3_VERIFIED_STATUS.md` | This file (verified G3 status) |
| `.agents/g3_evidence_summary.txt` | Sanitized concise evidence (separate text file) |
| `/tmp/g3_final_evidence.md` | Prior evidence from previous session (not modified) |
| `/tmp/g3_p3_evidence_20261229064724_v2/` | Phase 3 evidence dir (700, private) |
| `/home/hi/.g3_scratch_ebec1d3_20261229/build/tests_stripped_env.log` | Dev build test log |
| `/home/hi/Projects/rwm-review` | Branch `refactor/phase3-remediation` @ `ebec1d3` |
