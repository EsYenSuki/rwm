# W09 — Authoritative Picom source/config/shaders

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d4337ae48ffeQc7CC3Uee6XoE8`
- Mode: read-only; external references not modified
- Authorized scope:
  - `/home/hi/Projects/picom`
  - `/home/hi/.config/AnDWM/scripts/picom.conf`
  - embedded shaders/patch in Picom source (`SHADER_PATH=none`)
  - no optional references
- Status: completed after user supplied authoritative paths; report integrated into `../PICOM_COMPATIBILITY.md` and `../ARCHITECTURE.md`

## Evidence summary

- **Repo state**: `feature/workspace-zoom-liquidglass` at `8ebe748664ea22dc8e463c839da9366052f2c94c` (`Add workspace zoom liquidglass feature`, 2026-12-21); no tracked modifications; untracked `src/backend/gl/anime4k.c` (1,199 lines) and `.h` (21 lines) — multi-pass mpv-style shader runner (`//!HOOK`, `//!BIND`, `//!SAVE`, `//!WIDTH`, `//!HEIGHT`); no `anime4k-shader` configured. Other ref `next` at `244c795`. Config 10,583 bytes.
- **Effective config**: EGL backend, vsync, dithered-present, shadow true (radius 18/offset -18,-18/opacity 0.5), fading false, frame-opacity 0.5, corner-radius 18, blur dual_kawase strength 6 (4 iterations via `strength_iterations[]`/`strength_offsets[]` `blur.c:222–226`), liquid-glass true (focus strength 100/distance 80/aberration default; unfocus 60/30; zoom 0.95/0.98; min-scale 0.5; saturation 1.5; curve `(1.0,0.1,1.0,0.1)`; transition 200 ms/curve `(0.5,0.0,0.5,1.0)`), use-damage true, unredir-if-possible true, detect-client-opacity false, zoom-follow-mouse false; external shader options commented out.
- **Rules**: config has ordered `rules:` block (`picom.conf:136+`) with class/class_i/window_type/focused/!focused/fullscreen/role matching, animation trigger/preset tuples (`open`, `close`, `show`, `hide`, `geometry`, `workspace-fly-in/out` + `appear`/`disappear`/`fly-in/out` etc.), suppression lists, dock (`dwm-dock-panel`, `dwm-dock-trigger`, `dwm-dock-icons`) fly-in/out, `finder`/`clipboard`/`dwm-finder-marker` glass, `dwm` bar glass, `dwm-clock-ex` no blur, `state-notify` shadow, `role='PictureInPicture'`, fullscreen no blur, client app rules.
- **Liquid glass**: integrated into dual-kawase blur/upsample (`gl_create_glass_shader` `blur.c:884+`, `gl_dual_kawase_blur` `blur.c:217–513`, `gl_glass_pass` `blur.c:515+`); standalone/`liquid-glass-no-dual-kawase` uses source directly with refraction/aberration; embedded GLSL 330 shaders; simplex noise `perturb()` (`shaders.c:275–349`); SDF rounded mask (`shaders.c:86–129`); Bayer dithering (`shaders.c:250–273`); GL requirements GL 3.3+/GLSL 330, FBO ping-pong/pyramid, 8+ texture units, `GL_EXT_EGL_image_storage`; gradient blur levels sampled in glass shader; bezier easing in shader.
- **Rule precedence (orchestrator-corrected)**: W09 report said first-match-wins; verified actual: all matching rules in `rules:` fold via `win_maybe_options_fold` (`wm/win.c:973–990`, `1067–1073`), later config rules override earlier for fields explicitly set (sentinel `-1`/NaN/tristate unknown); `c2_match` early return applies to condition lists only. `parse_rules` order + head insertion + `foreach_rev` produce config-order iteration.
- **Unresolved gaps**: full glass FBO math not fully line-by-line audited; exact transition curve interpolation path; workspace-zoom/liquidglass branch interplay; Anime4K wiring/build; c2 window_type atom mapping details; rwm/Picom interface mapping (dock trigger mismatch, window_type rules vs no own-window types) recorded by W06/orchestrator.
- **Classification**: Picom refs source/config analysis complete; rwm compatibility needs-change/gated for any port; external refs untouched.
