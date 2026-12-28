# Procedural decisions and policy gates (Phase 1)

No architecture decisions are recorded here. These entries record user policy constraints and procedural actions only.

## D-001 — Dedicated branch, preserve user work

- Created `refactor/phase1-discovery` from `4a436bd` with `git switch -c` before any file was written.
- `main` remains at `4a436bd`; no edits to `main`.
- Existing repos with user changes (`/home/hi/Projects/rwm-bk`, `/home/hi/Projects/rwm-bk-2`) were inspected read-only and not modified. `/home/hi/Projects/picom` and authoritative config were inspected read-only and not modified.
- All Phase 1 worker investigations are read-only. Future independent writes must use separate branches/worktrees.

## D-002 — Phase 1 boundary

- Only `.agents/` records are written/committed on `refactor/phase1-discovery`.
- No architecture decisions, refactoring, implementation, builds, or tests that alter code in Phase 1.

## D-003 — Strict gate order (user constraint)

1. Inspect all refs before Terra plan. **Satisfied in Phase 1:** all repo/external/authoritative refs inspected read-only; worker evidence integrated; no Terra plan produced.
2. X11 refactor and validation before native Wayland, effects, optimization. **Not started/blocked:** gate 1 complete, awaiting next explicit gated instruction; G2 must precede G3–G5.
3. One shared core/UI/draw_bar/config; external Picom stays X11. Constraint recorded; no architecture decision/validation performed in Phase 1.

No work may cross a later gate before the preceding gate is satisfied.

## D-004 — Picom references gate

- Initially recorded as pending user confirmation for Picom source/patches/config/shaders paths.
- During Phase 1 the user supplied authoritative values:
  - `PICOM_SOURCE_PATH=/home/hi/Projects/picom`
  - `PICOM_CONFIG_PATH=/home/hi/.config/AnDWM/scripts/picom.conf`
  - `SHADER_PATH=none` (shaders embedded in picom patch/source)
  - `OPTIONAL_REFERENCE_PATHS=none`
- Gate status updated: **resolved** — W09 completed read-only analysis and evidence is integrated in `PICOM_COMPATIBILITY.md`/`ARCHITECTURE.md`.
- External references must not be changed; verified untouched in Phase 1.

## D-005 — Model policy (user constraint)

- Use non-OpenAI coordinated workers. Preferred local model: `local/PSU-LLM2/psu-qwen`; fallback `opencode/deepseek-v4.1-flash-free` or another confirmed cheap non-OpenAI model.
- No OpenAI API/model calls from this Phase 1 session from this point forward.
- Initial bootstrap for policy handoff was attributed by the parent brief to `openai/gpt-6.3-astra`; recorded in `MODEL_USAGE.md` without fabricating token/cost data.

## D-006 — Orchestrator verification of worker evidence

- Read-only spot-checks were performed on worker claims that conflicted with each other or with source (`wm.rs` RandR/strut handlers, `drag_pointer` location, scroll-wheel scope, dock-trigger class property, Picom rule-order semantics).
- Corrections were recorded in `ARCHITECTURE.md`, `PICOM_COMPATIBILITY.md`, and affected `workers/W*.md` files; no source edits or architecture decisions resulted.
