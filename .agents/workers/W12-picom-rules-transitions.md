# W12 — Audit: Picom transitions, animations, C2 rules, workspace zoom

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d432d231fffemO6c39DpG28VyJ`
- Mode: read-only; no writes/builds/tests
- Scope: `/home/hi/Projects/picom`, `/home/hi/.config/AnDWM/scripts/picom.conf` (read-only)
- Status: completed; evidence integrated

## Verified findings

- **Cubic bezier** (`src/transition/curve.c:27–83`): Mozilla/Servo-style bezier solver; polynomial `cx=3*x1, bx=3*(x2-x1)-cx, ax=1-cx-bx`; Newton 8 iterations threshold `1e-7` with bisection fallback; `curve_sample()` returns clamped y.
- **Per-window glass transition** (`src/wm/win.c:1771–1865`): animates strength, aberration, distance, zoom from focus/unfocus targets; duration `liquid_glass_transition_duration` ms; curve `liquid_glass_transition_curve[4]`; elapsed accumulates `delta_t`; transition direction uses `glass.*_from` when focus target changes. Time source: `draw_callback_impl` (`picom.c:1963–1969`) delta into `handle_pending_updates()`/`win_process_animation_and_state_change()` (`1881–1886`), elapsed in script memory (`win.c:1882–1883`); finished when elapsed ≥ duration.
- **Animation triggers** (`src/config.h:66–98`): 11 triggers show, hide, increase/decrease-opacity, open, close, size, position, color, workspace-fly-in/out; `geometry` alias = size+position (`config_libconfig.c:370–379`). Presets (`data/animation_presets.conf`) include disappear, appear, slide-in/out, fly-in/out, geometry-change, workspace-fly-in/out; cubic-bezier curves and output parameters (opacity, offset, scale, crop, shadow, blur-opacity, saved-image-blend).
- **Animation rule accumulation** (`config_libconfig.c:301–318`): `set_animation()` sets per-trigger first-match (non-null override) while general `rules:` window options fold all matching rules with later config rules overriding earlier set fields (`wm/win.c:973–990`, `1067–1073`; `wm/win.h:368–427`). Suppressions parsed to trigger bitmask (`config_libconfig.c:385–440`).
- **C2 atoms** (`src/c2.c:230–261`): pid/x/y/x2/y2/width/height/widthb/heightb/border_width/fullscreen/override_redirect/argb/focused/group_focused/wmwin/bounding_shaped/rounded_corners/window_type/name/class_g/class_i/role/urgent (plus arbitrary X property lookup). `window_type` matches window property atom; class_g/class_i map client WM_CLASS fields; role maps WM_WINDOW_ROLE.
- **Matchers** (`c2.c`): exact/inequality/contains/starts/wildcard/PCRE; `!` existence prefix; config `_NO_ANIMATION@ != 1` is arbitrary X property lookup never set as built-in by Picom.
- **Blur gradient** (`config_libconfig.c:691–736`; `shaders.c:962–997`; `blur.c:373–438`): direction horizontal/vertical; 1–8 ascending [position%, amount%] points; GL samples multiple pyramid levels and interpolates.
- **Workspace zoom branch** (`src/picom.c:149–188`, `1906–1935`; `wm/win.c:1957–2013`; `common.h:211–217`): zoom target/focal interpolation via bezier; Unix socket `/tmp/picom-<display>.sock` and `--zoom` CLI; `zoom-follow-mouse=false` in config. Workspace switch triggers map MAPPED→UNMAPPED to workspace-fly-out, UNMAPPED→MAPPED to workspace-fly-in; `workspace_switch_active` deactivates after `workspace_transition_quiet` (2 frames) idle. `workspace_change_triggered` resets idle counter.
- **Rule order** (confirmed prior correction): all matching rules fold; later config rules override earlier explicit fields; animations first-match per trigger.
- **Alpha/damage/shadow/opacity**: script outputs 15 fields (`win.h:305–326`); `opacity`, `blur_opacity`, `opacity_prop`, `opacity_set` (`win.h:181–190`); shadow opacity/scale/offset animated by presets; workspace transition quiet gating (`picom.c:1906–1935`).

## Unverified / unresolved

- `saved-image-blend` renderer compositing during geometry-change not fully audited.
- Exact use-damage interaction during animations not fully traced beyond forced repaint.
- `no-fading-destroyed-argb` check for workspace-fly-out not verified.
- Whether `set_animation` first-wins semantics align with all config rule combinations; config-specific unsupported/typo tokens not fully parsed/evaluated.
- Some worker cited preset count mismatch (8 vs 9 listed); evidence table lists 9 presets.
