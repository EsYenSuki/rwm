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

## Gated future work (NOT started; do not start without next explicit instruction)

| Gate | Work | Status |
| --- | --- | --- |
| G1 | Inspect all refs before Terra plan | **satisfied in Phase 1** — all git refs and authoritative refs inspected read-only; evidence integrated; no Terra plan created |
| G2 | X11 refactor and validation | **blocked/not started** — G1 now satisfied; requires next gate authorization before any code change |
| G3 | Native Wayland work | **blocked** — blocked_by G2 |
| G4 | Effects port incl. Picom-derived effects | **blocked** — blocked_by G2, G3 |
| G5 | Optimization | **blocked** — blocked_by G2, G3, G4 |

## Gate reminder (user constraint)

1. All refs inspected before Terra plan (done in Phase 1).
2. X11 refactor and validation must precede native Wayland, effects, and optimization.
3. One shared core/UI/draw_bar/config; external Picom remains X11.
