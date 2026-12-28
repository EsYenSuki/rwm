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
- Final validation: `git diff --cached --check` clean; only `.agents/**` staged/committed on `refactor/phase1-discovery` (claim/commit id reported in final summary). External refs untouched.
