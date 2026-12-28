# Phase 1 task queue

Status legend: pending | in_progress | done | blocked

## Phase 1 discovery (read-only workers) — completed

| ID | Scope | Owner | Model | Status |
| --- | --- | --- | --- | --- |
| T01 | X11 client/monitor/window-manager state | W01 | local/PSU-LLM2/psu-qwen | done (orchestrator corrected RandR/strut claims) |
| T02 | X11 layouts and window policies | W02 | local/PSU-LLM2/psu-qwen | done |
| T03 | X11 input handling | W03 | local/PSU-LLM2/psu-qwen | done |
| T04 | X11 UI rendering/widgets/bar/tray/overlays | W04 | local/PSU-LLM2/psu-qwen | done |
| T05 | X11 config/IPC/animations/optimizations/render backends | W05 | local/PSU-LLM2/psu-qwen | done |
| T06 | rwm X11 Picom/effect-facing hooks and atoms | W06 | local/PSU-LLM2/psu-qwen | done |
| T07 | Existing refactor/Wayland framework inventory (rwm-bk) | W07 | local/PSU-LLM2/psu-qwen | done |
| T08 | Prior Wayland implementation/hardware capabilities (rwm-bk-2 + wiki) | W08 | local/PSU-LLM2/psu-qwen | done |
| T09 | Authoritative Picom source/patches/embedded shaders/effective config | W09 | local/PSU-LLM2/psu-qwen | done (rule-order wording corrected by orchestrator) |

## Integration tasks (orchestrator) — completed in Phase 1

| ID | Task | Status |
| --- | --- | --- |
| T10 | Integrate worker reports into `.agents/` records and classify shared/specific/partial/needs-change | done |
| T11 | Record Picom enabled effects/parameters/ordering/compatibility/gaps | done |
| T12 | Commit Phase 1 records only and report branch/commit/workers/blockers | done (this commit on `refactor/phase1-discovery`) |

## Phase 2 pre-planning audits (completed 2026-12-28, read-only non-OpenAI)

| ID | Task | Owner | Session | Status |
| --- | --- | --- | --- | --- |
| T13 | X11 refactor coupling audit | W10 | `ses_d432d2318ffebdGbVlmR2KRTfk` | done |
| T14 | Picom liquid-glass/FBO/sampling/alpha/damage deep audit | W11 | `ses_d432d2320ffecaOT77hKTyc07D` | done (strength-6 row corrected by orchestrator) |
| T15 | Picom transitions/C2 rules/workspace zoom audit | W12 | `ses_d432d231fffemO6c39DpG28VyJ` | done |
| T16 | Framework tradeoff evidence | W13 | `ses_d432d231cffefmEfWq608cCemW` | done |
| T17 | Rendering/presentation/DRM/input tradeoff evidence | W14 | `ses_d432d2319ffeoZssKARbfg6gRY` | done |
| T18 | Single Terra Phase 2 planning invocation (`openai/gpt-6.1-terra`) | orchestrator | `ses_d43253970ffeFk4DQQTdgJXeQ6` | done once; architect session ended |
| T19 | Persist Phase 2 plan in `.agents/` (`PHASE2_PLAN.md`, `CONTRACTS.md`) | orchestrator | n/a | done |
| T20 | Independent non-OpenAI review of Phase 2 plan (W15) + integrate findings + commit | W15 `ses_d432344a3ffeUUvSutD4Y5EYhK` / orchestrator | done: approve-with-changes; must-fixes integrated | done (pending commit) |
| T21 | Phase 3.0 baseline/safety + fixtures + W16 | W16 | pending | done: fixtures script + baseline captured, 260 tests pass ✅ |
| T22 | Phase 3.1 core extraction + W17 + defect fix | W17 | `ses_d4338f702ffe2Su56IiAHg7J2s` | done: core extracted, 3 defects fixed, 275 tests pass ✅ |
| T23 | Phase 3.2–3.4 X11 state/UI/renderer refactor + validation/regression gate 3 | Phase 3 workers/orchestrator | pending | **G3 OPEN** — integrations merged, 313 tests pass, duplicate elimination PASS, core extraction PASS, X11 isolation PASS. FAIL: `draw_bar()` at ui/bar.rs:574 has ZERO production callers (wm.rs::draw_bars() uses 34 direct self.drw.* calls). BLOCKED: Picom visual regression, performance comparison, live desktop keyboard tests. Independent review: G3_INDEPENDENT_REVIEW.md R0–R7. T24 Phase 4 premature — NOT STARTED until G3 closes. |
| T24 | Phase 4 nested/native Wayland + DRM/planes/cursors/sync/XWayland + gate 4 | Phase 4 workers/orchestrator | pending | blocked by gate 3 |
| T25 | Phase 5 enabled Picom effects compatibility + gate 5 | Phase 5 workers/orchestrator | pending | blocked by gate 4 |
| T26 | Phase 6 optimization/comparative validation + gate 6 | Phase 6 workers/orchestrator | pending | blocked by gate 5 |
| B1 | Baseline build/tests before extraction | orchestrator | done: release build offline OK; pure tests 249 pass/1 ignored; full test failure noted | done |

## Gated future work (NOT started; do not start without next explicit instruction)

| Gate | Work | Status |
| --- | --- | --- |
| G1 | Inspect all refs before Terra plan | **satisfied in Phase 1** — all git refs and authoritative refs inspected read-only; evidence integrated; no Terra plan created |
| G2 | X11 refactor and validation | **OPEN** — core extraction DONE, duplicate elimination DONE, draw_bar NOT consumed, Picom visual regression BLOCKED, performance comparison MISSING. G3_INDEPENDENT_REVIEW.md details all R0–R7 results. Phase 4 premature. |
| G3 | Native Wayland work | **blocked** — blocked_by G2 |
| G4 | Effects port incl. Picom-derived effects | **blocked** — blocked_by G2, G3 |
| G5 | Optimization | **blocked** — blocked_by G2, G3, G4 |

## Gate reminder (user constraint)

1. All refs inspected before Terra plan (done in Phase 1).
2. X11 refactor and validation must precede native Wayland, effects, and optimization.
3. One shared core/UI/draw_bar/config; external Picom remains X11.
