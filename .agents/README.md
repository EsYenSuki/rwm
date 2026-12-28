# RWM Phase 1 agent memory

Scope: Phase 1 discovery and evidence collection for unified RWM only. No architecture decisions, refactors, or implementation have been made.

- Branch: `refactor/phase1-discovery`
- Base commit: `4a436bd14799667e2c40b3da70d5423118f6871d` (`main`, untouched)
- Working tree: clean before `.agents/` records; only `.agents/` is committed on this branch
- Status: Phase 1 discovery complete; workers W01–W09 integrated; Gate G1 satisfied; future gates G2–G5 blocked/not started
- Phase 1 records: `ARCHITECTURE.md`, `DECISIONS.md`, `INTERFACES.md`, `TASK_QUEUE.md`, `PROGRESS.md`, `DEPENDENCIES.md`, `FILE_OWNERSHIP.md`, `PICOM_COMPATIBILITY.md`, `TEST_RESULTS.md`, `PERFORMANCE.md`, `BLOCKERS.md`, `MODEL_USAGE.md`, `REFS_INVENTORY.md`, `USER_BRIEFS.md`, `workers/`

Reference source locations inspected read-only:
- X11 baseline: `/home/hi/Projects/rwm` (this branch)
- Existing refactor/Wayland work: `/home/hi/Projects/rwm-bk` (dirty, user changes; not modified)
- Prior Wayland checkpoints + vendored Smithay: `/home/hi/Projects/rwm-bk-2` (dirty, user changes; not modified)
- Wiki evidence: `/home/hi/llm-wiki`
- Authoritative Picom references (supplied by user during Phase 1):
  - `PICOM_SOURCE_PATH=/home/hi/Projects/picom`
  - `PICOM_CONFIG_PATH=/home/hi/.config/AnDWM/scripts/picom.conf`
  - `SHADER_PATH=none` (shaders embedded in picom patch/source)
  - `OPTIONAL_REFERENCE_PATHS=none`
