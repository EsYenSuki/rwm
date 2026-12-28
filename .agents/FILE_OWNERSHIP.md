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

## Future write policy (not started)

Independent writes, when later gates open, must use separate branches/worktrees and disjoint file ownership. This Phase 1 record does not assign future implementation ownership.
