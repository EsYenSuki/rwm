# File ownership (Phase 1 + Phase 2 pre-planning)

Phase 1 and Phase 2 pre-planning workers (W01–W14) are read-only. No worker owns write access to source or other repos. All workers have completed; orchestrator only wrote `.agents/**` on dedicated branches. Phase 3+ implementation ownership will be assigned per task/worktree after the Phase 2 plan is committed; no merge to `main` without explicit user instruction.

## Orchestrator write scope (only)

- `/home/hi/Projects/rwm/.agents/**`
- Branch `refactor/phase1-discovery` only; `main` untouched.

## Read-only worker scopes

| Worker | Allowed read scope | Writes |
| --- | --- | --- |
| W01 | `/home/hi/Projects/rwm/src/wm.rs`, `tree.rs`, `main.rs` and closely related state files | none |
| W02 | `/home/hi/Projects/rwm/src/tree.rs`, `wm.rs`, `config.rs` (layout/policy functions) | none |
| W03 | `/home/hi/Projects/rwm/src/keys.rs`, `main.rs`, `wm.rs` input handlers | none |
| W04 | `/home/hi/Projects/rwm/src/bar.rs`, `drw.rs`, `tray.rs`, `clock.rs`, `status.rs`, `dock.rs`, `finder*.rs`, `notification.rs`, `clipboard.rs`, `mpris.rs`, `sound.rs`, `dim.rs`, `icon.rs`, `text.rs`, `rwm_bridge.rs` | none |
| W05 | `/home/hi/Projects/rwm/src/config.rs`, `main.rs`, `rwm_bridge.rs`, `gl*.rs`, `egl.rs`, `vk*.rs`, `shaders/`, `simd.rs`, `dim.rs` + animation/effect code | none |
| W06 | `/home/hi/Projects/rwm/src/**` (Picom/effect-facing hooks/atoms only; no external reads) | none |
| W07 | `/home/hi/Projects/rwm-bk/**` (read-only; includes user's uncommitted changes) | none |
| W08 | `/home/hi/Projects/rwm-bk-2/**`, `/home/hi/llm-wiki/**`, safe read-only local capability probes | none |
| W09 | `/home/hi/Projects/picom/**`, `/home/hi/.config/AnDWM/scripts/picom.conf` (read-only) | none |

## Phase 3 write ownership (active)

- Orchestrator: branch `refactor/phase3-x11`, worktree `/home/hi/Projects/rwm-phase3`: GPU test serialization (`src/gl_api.rs`, `src/gl.rs`, `src/vk_render.rs`, `src/vk.rs`), services extraction (`src/services/**`, legacy re-exports), shared render/UI seams (`src/render/**`, `src/ui/**`), X11 bar adapter rewiring (`src/bar.rs`, `src/drw.rs`, `src/wm.rs`), integration, `.agents/**` coordination. W16/W17 commits are integrated only after independent/orchestrator review; neither worker writes to `refactor/phase3-x11` directly.
- W16: branch `refactor/phase3-fixtures`, worktree `/home/hi/Projects/rwm-p3-fixtures`: `scripts/x11_fixtures.py`, `tests/fixtures/x11/**`, `.agents/baseline/**`, `.agents/workers/W16-fixtures.md`; read-only elsewhere; no `src/` edits.
- W17: branch `refactor/phase3-core`, worktree `/home/hi/Projects/rwm-p3-core`: `src/core/**`, compatibility re-exports in `src/tree.rs`/`src/keys.rs`, `src/main.rs` module declaration, `.agents/workers/W17-core-extract.md`; no other src edits unless minimal and reported.
- Integration rule: only orchestrator merges/cherry-picks reviewed worker commits into `refactor/phase3-x11`; no worker merges branches or touches `main`.
