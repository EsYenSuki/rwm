# Blockers and open gates (Phase 1)

Status: Phase 1 discovery complete. Phase 3 worktrees have defects fixed and all tests passing. No Phase 1 evidence blockers remain.

## Gate status

- **G1 (satisfied in Phase 1):** inspect all refs before Terra plan. Git refs for `/home/hi/Projects/rwm`, `/home/hi/Projects/rwm-bk`, `/home/hi/Projects/rwm-bk-2`, `/home/hi/Projects/picom`, authoritative config, and `/home/hi/llm-wiki` evidence were inspected read-only; W01–W09 reports integrated; `REFS_INVENTORY.md` cross-checked. No Terra plan produced.
- **G2 (pending Phase 2 plan):** X11 refactor and validation must precede native Wayland, effects, optimization. Pre-planning audits W10–W14 are complete, W15 independent review done, Phase 2 plan persisted. Phase 3 worktrees created and tests passing; Gate 3 (X11 regression validation) not yet complete — integration of worktree branches needed.
- **G3 (blocked by G2):** native Wayland work blocked by X11 refactor/validation.
- **G4 (blocked by G2/G3):** effects port including Picom-derived effects blocked; external Picom remains X11 by constraint.
- **G5 (blocked by G2/G3/G4):** optimization blocked.
- **Picom paths gate (resolved):** user supplied authoritative values (`PICOM_SOURCE_PATH=/home/hi/Projects/picom`, `PICOM_CONFIG_PATH=/home/hi/.config/AnDWM/scripts/picom.conf`, `SHADER_PATH=none`, `OPTIONAL_REFERENCE_PATHS=none`); W09 read-only analysis completed; external references untouched.
- **Model policy:** no OpenAI calls by Phase 1 orchestrator/workers; all workers W01–W14 used `local/PSU-LLM2/psu-qwen`; tokens/cost unknown. The user explicitly authorized exactly one `openai/gpt-6.1-terra` Phase 2 planning call (no repo exploration/operations/implementation); no other OpenAI use authorized except later escalation rule.

## Potential gaps to track for later gates (evidence, not Phase 1 blockers)

- Existing user changes in `rwm-bk` and `rwm-bk-2` remain untouched; any integration strategy is future gated work. Current branch has no Wayland source/vendored Smithay.
- Authoritative Picom config differs from older wiki path (`/home/hi/.config/mango/config.conf`); use `/home/hi/.config/AnDWM/scripts/picom.conf`.
- Picom compatibility gaps (details in `PICOM_COMPATIBILITY.md`):
  - `dwm-dock-trigger` has WM_NAME only, no WM_CLASS, while Picom rules match `class_g='dwm-dock-trigger'`.
  - rwm own bar/center/dock/marker windows lack `_NET_WM_WINDOW_TYPE`/`_NET_WM_STRUT`/`_NET_WM_STATE_SKIP_*`; Picom rules relying on `window_type` for rwm surfaces do not match by property.
  - Config line `picom.conf:315` contains `class_g='state-notify,'` (trailing comma) possibly ineffective; separate `state-notify` rule at 325.
  - No Picom rules target `dwm-mpris-volume-marker` / `-larg`.
  - Picom liquid-glass/FBO/transition/workspace-zoom audit closed in pre-planning (W11/W12; details in `PICOM_COMPATIBILITY.md`); remaining unverified: saved-image-blend geometry compositing, animation-frame damage exactness, workspace-fly-out no-fading check, Anime4K untracked/disabled, full XDamage interaction; shader model differs from rwm GLSL 120/Vulkan SPIR-V.
  - Baseline validation: full `cargo test --offline --quiet` fails 4 GL/Vk tests in this headless/X11 environment and aborts in `gl::tests::fallback_can_be_disabled`; pure non-GL/Vk subset passes 249/0 failed/1 ignored. Release offline build succeeds.
- X11 baseline gaps noted by workers:
  - no runtime config parser (`README.md:50`); all constants compile-time; static keymap.
  - maximize state handled via EWMH but no `ToggleMaximize` action/keybinding.
  - restart has no tag/selection persistence.
  - no root pointer-button scroll wheel handling found; no touch down/move/up/tap/pinch/two-finger gestures (only 3-finger libinput swipe); no pointer confinement; XTest used for browser PiP automation; no XRecord.
  - `rwm_bridge` JSON socket only YouTube/MPRIS bridge; no generic stdin/stdout/HTTP WM control.
  - several Picom/visual hooks tied to XRender/X11 windows; GL and Vulkan shader paths divergent.
- Wayland prior evidence limits (outside branch, read-only):
  - current session was observed as X11 `rwm --vulkan` with Picom; HDMI-A-1 physically disconnected during W08 probe (prior wiki measurements on HDMI were 2026-12-27 logs, not re-run).
  - on-screen multi-output/per-monitor behavior, VT resume/hotplug, live tray DBusMenu refresh, real game/Vulkan direct scanout, input-to-photon latency, liquid-glass/effects mapping, and full X11 `wm.rs` parity are unverified/needs-change.
  - rwm-bk gaps: layer-shell absent, screencopy absent/OCR deferred, SNI tray placeholder, no Wayland notification module, audio/brightness deferred, multi-monitor FocusMon/TagMon deferred, interactive move/resize/floating deferred, clipboard cross-session history gap, restart deferred, no single entry point.
  - rwm-bk `src/core/*` is backend-neutral and partially re-exported by rwm-bk X11 files; rwm-bk-2 has much larger untracked Wayland/effects surface. No decision made which (if any) to use.
- Model token/cost usage unknown (no pricing/token fields from discovery/subagent API); recorded as unknown.
