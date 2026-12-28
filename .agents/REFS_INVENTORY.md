# Reference and git-ref inventory (Phase 1 gate G1)

Evidence gathered read-only on 2026-12-28. No external worktree was changed.

## `/home/hi/Projects/rwm` (working repo, current branch)

- Remote: `origin https://github.com/EsYenSuki/rwm`
- `HEAD` / `main` / `origin/main` / `refs/remotes/origin/HEAD`: `4a436bd14799667e2c40b3da70d5423118f6871d` (`fix : finder clock graphics glitch half left / right swap in vulkan renderer`, 2026-12-26)
- New branch: `refs/heads/refactor/phase1-discovery` at same base commit
- No tags, no stash; one worktree; reflog shows only clone + branch checkout.
- Working tree before Phase 1 records: clean; no user edits in this checkout.

## `/home/hi/Projects/rwm-bk` (external, read-only; user work present)

- Remote: `origin https://github.com/EsYenSuki/rwm.git`
- Refs:
  - `refs/heads/main` = `094a00a32c20e4b1b549bd3c807273f077011512` (`wayland : phase 0 - 8a`), ahead of `origin/main` (`64811d4`)
  - `refs/remotes/origin/main`, `refs/remotes/origin/HEAD` = `64811d47d0cbf8ea0e377670d35ea504c21cb608`
  - `refs/rollback/pre-bar-drag-fixes` = `754eda1542da84f08cd5b10827141893b0302b3e`
  - `refs/stash` / `stash@{0}` = `648e5c2a4c818c5cc80f841ed5bb91df61302573` (`On master: wip-stash-before-fixes-user-approved`)
  - `refs/agents/ff8f2990-7adf-4960-82ab-505928d5f2cf/checkpoints/turn/0` = `edafaf5ba2c2de575ebf639a2102ff47a001d51f`
- Worktree: dirty; 17 tracked modified files + 1 untracked `src/wayland/cursor.rs`; diff stat reported 17 files changed, 686 insertions(+), 231 deletions(-).
- Docs present: `docs/wayland-phase0.md` … `docs/wayland-phase8a.md` (phase 0 references `/home/hi/.opencode/plan/rwm-wayland-plan.md`).

## `/home/hi/Projects/rwm-bk-2` (external, read-only; user work present)

- Remote: `origin https://github.com/EsYenSuki/rwm`
- Refs:
  - `refs/heads/main` = `85ca7d754a99df39ce8430ef15eb83084aa77e25` (`checkpoint 2`), ahead of `origin/main` by commits `1b677c9` (`checkpoint 1`) + `85ca7d7`
  - `refs/remotes/origin/main`, `refs/remotes/origin/HEAD` = `4a436bd14799667e2c40b3da70d5423118f6871d`
- No tags/stash; one worktree.
- Worktree: dirty; 33 modified tracked files, untracked `src/wayland/*` modules (animation_curve, backdrop_pipeline, control, dock, drm, drm_probe, effects, modes, monitor, screencopy, tearing, tray_menu, wallpaper, window_animation, workspace), and untracked `vendor/smithay/**` with `RWM-PATCHES.md`.

## `/home/hi/Projects/picom` (external authoritative Picom source, read-only)

- HEAD branch: `feature/workspace-zoom-liquidglass` at `8ebe748664ea22dc8e463c839da9366052f2c94c` (`Add workspace zoom liquidglass feature`); tracks `origin/feature/workspace-zoom-liquidglass`.
- Other refs: `next` / `origin/next` / `origin/HEAD` at `244c795714107402bdc5b95ce82254674c292841` (`Merge pull request #1549 ...`); no stash/tags listed.
- Local changes: no tracked modifications; untracked local files `src/backend/gl/anime4k.c` and `src/backend/gl/anime4k.h` (untracked local patch; W09 analysis complete in `PICOM_COMPATIBILITY.md`).
- Config: `/home/hi/.config/AnDWM/scripts/picom.conf` exists, 10,583 bytes, mtime 2026-12-23 19:02:22 +0700.
- Note: `/home/hi/Projects/picom-2` exists but is outside authoritative references (`OPTIONAL_REFERENCE_PATHS=none`); not inspected.

## Reference source locations

- Wiki root `/home/hi/llm-wiki`: `raw/` immutable notes, `wiki/` articles; rwm articles dated 2026-12-27 (`wayland-compositor-completion`, `wayland-effects-port`, `wayland-x11-policy-parity`). No unified-RWM brief file found verbatim.
- rwm-bk docs: `docs/wayland-phase0.md` documents pinned Rust `1.100.1`, Smithay git main `907cdaa774f9d7d62a2767a4de98bd4c6780df12` (2026-12-22), version `0.7.0`; Phase 0 probe facts and plan references.
- Authoritative Picom references (confirmed by user in Phase 1):
  - `PICOM_SOURCE_PATH=/home/hi/Projects/picom`
  - `PICOM_CONFIG_PATH=/home/hi/.config/AnDWM/scripts/picom.conf`
  - `SHADER_PATH=none` (embedded)
  - `OPTIONAL_REFERENCE_PATHS=none`
  - Earlier wiki raw path `/home/hi/.config/mango/config.conf` is historical, not authoritative for this task.

## Gate status

- **G1 satisfied in Phase 1:** all git refs/reference locations enumerated; W01–W09 reports integrated; conflicting claims/cross-checks verified read-only (RandR/strut handlers, drag_pointer location, Picom rule order, rwm own-window properties); external refs unchanged. No Terra plan produced.
