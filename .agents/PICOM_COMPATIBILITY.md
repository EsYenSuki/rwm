# Picom compatibility inventory (Phase 1 evidence)

Status: Phase 1 read-only analysis complete on 2026-12-28. Phase 2 pre-planning audit closed the previously partial liquid-glass/FBO/transition/rules/damage questions (W11/W12) with remaining unverified items listed below. No compatibility design, shader port, or code change was made. External Picom refs were not modified.

## Authoritative references (user-supplied)

- `PICOM_SOURCE_PATH=/home/hi/Projects/picom`
- `PICOM_CONFIG_PATH=/home/hi/.config/AnDWM/scripts/picom.conf`
- `SHADER_PATH=none` — shaders are embedded in picom source/patch; no external shader path
- `OPTIONAL_REFERENCE_PATHS=none`
- Gate status: **resolved for Phase 1 read-only analysis**; reports W06 (rwm hooks) and W09 (external Picom) integrated. External references unchanged.

## Picom source state (W09, read-only)

- `/home/hi/Projects/picom`: branch `feature/workspace-zoom-liquidglass`, HEAD `8ebe748664ea22dc8e463c839da9366052f2c94c` (`Add workspace zoom liquidglass feature`, 2026-12-21); other ref `next`/`origin/next`/`origin/HEAD` at `244c795`.
- Local changes: no tracked modifications; untracked `src/backend/gl/anime4k.c` (1,199 lines) and `src/backend/gl/anime4k.h` (21 lines) — multi-pass mpv-style shader runner (`//!HOOK`, `//!BIND`, `//!SAVE`, `//!WIDTH`, `//!HEIGHT`); no `anime4k-shader` set in config (commented out).
- Config file `/home/hi/.config/AnDWM/scripts/picom.conf` exists, 10,583 bytes, mtime 2026-12-23 19:02:22 +0700.
- `/home/hi/Projects/picom-2` exists but is outside authoritative references (`OPTIONAL_REFERENCE_PATHS=none`); not inspected.
- Older wiki raw notes reference `/home/hi/.config/mango/config.conf`; that path is historical and superseded by the authoritative config above.

## Effective top-level effects/config (`picom.conf`)

| Setting | Value | Evidence/note |
| --- | --- | --- |
| `shadow` | `true` | `picom.conf:7` |
| `shadow-radius` / offsets / opacity | `18`; `(-18,-18)`; `0.5` | `picom.conf:11–22` |
| `fading` | `false` | `picom.conf:29`; steps 0.03 defined but unused |
| `frame-opacity` | `0.5` | `picom.conf:48` |
| `corner-radius` | `18` | `picom.conf:55` |
| `backend` / `vsync` / `dithered-present` | `"egl"` / `true` / `true` | `picom.conf:104–115` |
| `blur-method` / `blur-strength` | `"dual_kawase"` / `6` | `picom.conf:73–77` |
| `liquid-glass` | `true` | `picom.conf:81` |
| `liquid-glass-strength-focus/unfocus` | `100` / `60` | `picom.conf:83–84` |
| `liquid-glass-distance-focus/unfocus` | `80` / `30` | `picom.conf:85–86` |
| `liquid-glass-zoom-focus/unfocus` | `0.95` / `0.98` | `picom.conf:87–88` |
| `liquid-glass-min-scale` / `saturation` | `0.5` / `1.5` | `picom.conf:89–90` |
| `liquid-glass-curve` / transition | `(1.0,0.1,1.0,0.1)` / `200 ms` curve `(0.5,0.0,0.5,1.0)` | `picom.conf:91–93` |
| `zoom-follow-mouse` | `false` | `picom.conf:96` |
| `unredir-if-possible` / `use-damage` | `true` / `true` | `picom.conf:120`, `129` |
| `detect-client-opacity` / `detect-rounded-corners` / `detect-transient` | `false` | `picom.conf:117–126` |
| External shader paths | commented out (`window-shader-fg`, `root-pixmap-shader`, `anime4k-shader`) | `picom.conf:62–70` |
| `rules:` block | present from `picom.conf:136` to end | overrides default type/blacklist behavior per W09 |

- W09/W11 verified `blur-strength=6` maps to dual-kawase **iterations 3, offset 2.50, min_radius 32, expand 49 px** from the 20-level table (`backend_common.c:278–320`, `blur.c:222–226`); W11's initial 4.25/33 row was strength 8 and was corrected after source spot-check.

## Rule precedence (W09 finding corrected by orchestrator)

- `parse_rules()` (`config_libconfig.c:990–1003`) processes config list in order; each parsed condition is inserted at the list head via `list_insert_after(list, ...)` (`c2.c:1926`, `384`; `utils/list.h:25`).
- For Windows, `win_on_factor_change()` initializes `WIN_MAYBE_OPTIONS_DEFAULT` and calls `c2_condition_list_foreach_rev(&ps->o.rules, i)` with `win_update_rule()` (`wm/win.c:1067–1073`), which evaluates **each** rule with `c2_match_one()` and folds every matching rule's `window_maybe_options` into `w->options` using `win_maybe_options_fold(*wopts_next, w->options)` (`wm/win.c:973–990`). `foreach_rev` visits rules in config order (reverse of head-inserted list).
- Result: **all matching rules contribute; later rules in the config override earlier ones for any field they explicitly set** (sentinel `-1`/`NaN`/tristate unknown falls through; `wm/win.h:328–420`). There is no first-match stop for `rules:` blocks.
- The early `return true` in `c2_match()` (`c2.c:1938–1951`) applies to condition-list lookups (e.g., blacklists), not to the `rules:` fold. W09's wording "first-match-wins" is corrected accordingly: last-explicit-set-wins / fold-all-matches.
- Matching fields used by this config: `class_g`, `class_i`, `window_type` / `_NET_WM_WINDOW_TYPE_*` / `popup_menu` / `dropdown_menu` / `dnd`, `focused`, `!focused`, `fullscreen`, `role`, compound `||`/`&&`/`!`, and special `_NO_ANIMATION@ != 1`.
- Animation rules: `animations=(...)` trigger/preset sets with triggers `open`, `close`, `show`, `hide`, `geometry`, `workspace-fly-in/out`; presets include `appear`, `disappear`, `fly-in`, `fly-out`, `workspace-fly-in/out`, `geometry-change`; `suppressions=[...]` per animation. Config uses varying durations (0 to 0.4) and scales; `_NO_ANIMATION@ != 1` gates the global geometry-change animation.

## rwm X11 Picom-visible surfaces (W06, verified)

All rwm bar/dock/marker windows are override-redirect root children. Center/dock use 32-bit ARGB visual when available; bar sections use root visual; dock trigger/clock marker use input shapes.

| Surface | Count/scope | Visual/depth | WM_NAME / WM_CLASS | Effect-relevant evidence |
| --- | --- | --- | --- | --- |
| Bar tag strip/title/right sections (`barwin`, `bartitlewin`, `barkbwin`, `barrightwin`) | 4 per monitor | root visual/depth | WM_CLASS `dwm\0dwm\0` (`wm.rs:3175–3248`) | Matched by Picom `class_g='dwm'` rule (opacity 0.75, shadow off, no-dual-kawase, glass aberration 30/distance 25/strength 50/zoom 0.98); `set_bar_window_class` |
| Bar center/visualizer/popup surface `barcenterwin` | 1 per monitor | ARGB 32-bit when available else root | WM_CLASS bytes switched by `CenterKind`: `dwm\0dwm\0`, `finder\0finder\0`, `clipboard\0clipboard\0`, `notification\0notify\0`, `notification-history\0notify\0`, `state-notify\0state-notify\0` (`wm.rs:4356–4378`) | Shared by Finder/clipboard/notification/OSD; classes map to Picom rules below; initial class `dwm` |
| Clock text overlay `barclockwin` | 1 per monitor | ARGB 32-bit when available, input-transparent XShape | WM_NAME `dwm-clock-ex`; WM_CLASS `dwm-clock-ex\0dwm-clock-ex\0` (`wm.rs:3330–3381`) | Picom rule `class_g='dwm-clock-ex'` sets corner 0, blur off, shadow off, no-dual-kawase |
| MPRIS marker `mpris_markerwin` | 1 per monitor | root visual 24×16 | WM_NAME `dwm-mpris-volume-marker`; WM_CLASS instance/class `dwm-mpris-volume-marker`; hover class becomes instance `dwm-mpris-volume-marker`, class `dwm-mpris-volume-marker-larg` (`wm.rs:3384–3427`, `9099–9120`) | No direct Picom rule for either class in current config |
| Finder marker `finder_markerwin` | 1 per monitor | white root background, input-transparent XShape | WM_NAME `dwm-finder-marker`; WM_CLASS `dwm-finder-marker\0dwm-finder-marker\0` (`wm.rs:3429–3482`) | Picom rule `class_g='dwm-finder-marker'`: opacity 0, no-dual-kawase, glass strength 40/distance 20 |
| Dock trigger `dock.trigger` | 1 per monitor | InputOnly 1×1, override-redirect | WM_NAME `dwm-dock-trigger` (`wm.rs:3499–3526`); **no WM_CLASS set** | Picom rules reference `class_g='dwm-dock-trigger'` (see gaps); also `window_type='notification'` rule mentions `dwm-dock-icons` |
| Dock background `dock.bg` | 1 per monitor | ARGB 32-bit when available, input-transparent | WM_NAME + WM_CLASS `dwm-dock-panel` (`wm.rs:3546–3583`) | Comment `wm.rs:3542–3544` says class chosen so Picom rule matches and avoids dimming wash; Picom rule sets blur-strength 3, opacity 1, corner 24, glass strength 50/distance 20/zoom 0.99, dock fly-in/out animations |
| Dock icons `dock.icons` | 1 per monitor | ARGB 32-bit when available | WM_NAME + WM_CLASS `dwm-dock-icons` (`wm.rs:3588–3624`) | Picom rules: corner 0/blur off/shadow off/no-dual-kawase, opacity 1, dock fly-in/out animations |
| System tray (`tray.rs`) | 1 per screen | root visual; embedded icons ARGB | XEMBED `_NET_SYSTEM_TRAY_Sn` host; icon windows owned by clients | No rwm-set class; XRenderComposite blending in `drw.rs`; Picom sees client icon windows |
| OSD (`state-notify`) | shared center window | ARGB 32-bit | Center WM_CLASS `state-notify\0state-notify\0` (`wm.rs:11051`, `4365`) | Picom has `class_g='state-notify'` shadow rule (`picom.conf:325–330`); another rule has `class_g='state-notify,'` with trailing comma (`picom.conf:315`) |
| Tray/popup/Finder/clipboard/notification | shared center or client windows | ARGB / root | Finder/clipboard/notification classes as above; client popups carry client `_NET_WM_WINDOW_TYPE` | Picom blur/glass rules for `finder`, `clipboard`, `notification`, `notification-history` |

**Visual/visual discovery**: single scan for 32-bit TrueColor ARGB visual with non-zero alpha mask (`wm.rs:1335–1391`, `1571–1579`); `BAR_TRANSPARENT_PIXEL=0`; root colormap used for opaque bar; ARGB colormap for center/clock/dock.

**Other effect hooks observed by W06**:
- Finder/clipboard/notification render via GL into X pixmaps/pictures; XRender fade ramps (`drw.rs:700–769`, `899–940`, `1051–1096` for 12-stop opacity); OSD sprites via `drw.rs:848–894`, `1345–1369`, `1444–1500` with SIMD `soften_argb` (`simd.rs:380–444`); GL Kawase 5-pass bloom (`gl.rs:46–88`, `719–972`); Vulkan zero-copy DRI3/DMABUF presentation (`vk.rs:448–464`, `--vulkan`).
- No XDamage extension usage found in rwm; compositing uses XRenderComposite (`PictOpOver`/`PictOpSrc`) and Xlib copies (`drw.rs`).
- `popup_windows` and `overlay_windows` tracking lists (`wm.rs:1082`, `1085`) track override-redirect windows; rwm stacks its own layers manually.

## RWM class → Picom rule mapping (config-derived)

- `class_g='dwm'` (`picom.conf:430–438`): opacity 0.75, shadow false, no-dual-kawase, glass aberration 30/distance 25/strength 50/zoom 0.98. Applies to bar sections and normal center.
- `class_g='dwm-clock-ex'` (`picom.conf:290–296`): corner 0, blur-background false, shadow false, no-dual-kawase.
- `class_g='dwm-finder-marker'` (`picom.conf:367–373`): opacity 0, no-dual-kawase, glass strength 40/distance 20.
- `class_g='finder'` (`picom.conf:376–381`; blur gradient rule `359–364`): blur-background true, vertical gradient `((25,100),(100,25))`, corner 28, glass strength 40/distance 20, opacity 0.9.
- `class_g='clipboard'` (`picom.conf:383–388`; blur gradient rule `359–364`): glass strength 50/distance 25, opacity 0.83, corner 28, blur gradient.
- `class_i='notification'` / `class_i='notification-history'` (`picom.conf:359–364`, `298–301`): blur background gradient + corner 28; `window_type='notification' || class_g='dwm-dock-icons'` opacity 1. Note rwm's notification center sets WM_CLASS instance `notification`? Actual bytes: `notification\0notify\0` — first field is instance `notification`, second is class `notify`, so Picom `class_i='notification'` matches instance name; history bytes `notification-history\0notify\0` matches `class_i='notification-history'`. (In `set_bar_class` comment says history own instance while sharing `notify` class.)
- `class_g='dwm-dock-panel'` (`picom.conf:315–323`): blur-strength 3, opacity 1, corner 24, glass strength 50/distance 20/zoom 0.99; dock animations at `picom.conf:334–354` (fly-in/out down, duration 0.2, geometry/opacity suppressions); geometry animation rule `303–313`.
- `class_g='dwm-dock-icons'` (`picom.conf:290–296`, `298–301`, `303–313`, `334–354`): corner 0/blur off/shadow off/no-dual-kawase, opacity 1, animations.
- `class_g='dwm-dock-trigger'` (`picom.conf:290–296`, `315–323`, `334–354`): referenced, but rwm sets no WM_CLASS on trigger (gap below).
- `class_g='state-notify'` (`picom.conf:325–330`): shadow true, radius 18, offset -24/-24, opacity 1. `picom.conf:315` contains typo-like `class_g='state-notify,'` token.
- `window_type='notification'` / `'popup_menu'` / `'dropdown_menu'` / `'dnd'` rules (`picom.conf:143–170`, `290–354`, `390–398`): apply to windows whose X11 property is set. rwm clients can carry these types; rwm's own center/dock/marker windows do not set `_NET_WM_WINDOW_TYPE` (verified absence of own-window type property writes).
- `focused` / `!focused` (`picom.conf:178–199`): defaults opacity 0.84/0.8, shadow radius 16/7, glass aberration 50/25, distance 80/30, strength 100/60, zoom 0.95/0.98; client windows only (rwm own surfaces are override-redirect, not managed/focused clients).
- `fullscreen` (`picom.conf:390–398`): blur-background false, opacity 1, corner 0, no-dual-kawase, glass strength 10/distance 10.
- `role='PictureInPicture'` (`picom.conf:441–447`): opacity 1, shadow false, no-dual-kawase, blur off. rwm identifies PiP by `WM_WINDOW_ROLE="PictureInPicture"`/utility type + name (`wm.rs:2903–2920`), so Picom's role match aligns with rwm client PiP window.
- Client classes in config (`zen`, `vlc`, `discord`, `discord-overlay`, `Chromium`, `kitty`) are external client WM_CLASS values, not rwm-created classes.

## Compatibility gaps / risks (no fixes designed)

1. **Dock trigger class mismatch**: `picom.conf` rules match `class_g='dwm-dock-trigger'`, but rwm's InputOnly trigger sets only WM_NAME (`wm.rs:3520–3526`), no WM_CLASS. Effect may not apply as configured unless another layer supplies class/name fallback (not verified).
2. **Own-window `_NET_WM_WINDOW_TYPE`/strut/state absent**: rwm does not set `_NET_WM_WINDOW_TYPE`/`_NET_WM_STRUT(_PARTIAL)`/`_NET_WM_STATE_SKIP_*` on its own bar/center/dock/marker windows. Picom rules using `window_type='notification'`, `'popup_menu'`, `'dropdown_menu'`, `'dnd'` do not match rwm's own windows by property; only class-based rules apply. rwm's work-area handling uses its own monitor geometry, not its own struts.
3. **Typo-like rule token**: `class_g='state-notify,'` (`picom.conf:315`) likely does not match `state-notify`; actual shadow rule at `325` uses clean class.
4. **MPRIS marker classes**: `dwm-mpris-volume-marker` and hover class `dwm-mpris-volume-marker-larg` have no dedicated Picom rules in config (only default/class rules if any) — currently unruled.
5. **`dwm` rule affects all bar sections**: opacity 0.75 + liquid glass parameters apply to bar/visualizer; `dwm-clock-ex` has its own no-blur rule. Matching center window changes class dynamically (finder/clipboard/notification) so rules switch with owner state; possible race between WM_CLASS update and redraw/effect refresh is not verified.
6. **Shader/renderer gap**: Picom uses GLSL 330 desktop GL/EGL with FBO ping-pong, gradient blur levels, mask SDF, dithering, simplex-noise perturbation, chromatic aberration, bezier transition, and `GL_EXT_EGL_image_storage`; rwm X11 GL path uses GLSL 120 fixed-function compat context with Kawase bloom, Vulkan path uses GLSL 450/SPIR-V subset. No shared shader source or effect pipeline exists today; this is gated future work (G4, after X11 refactor/validation and native Wayland).
7. **Rule/effect details audited in Phase 2 pre-planning (W11/W12)**: liquid-glass shader math, FBO passes, texture formats, sampling/alpha, damage expansion, transition interpolation, preset/trigger semantics, workspace-zoom branch and C2 atoms were audited; see detailed section below. Remaining unverified: saved-image-blend compositing during geometry-change, exact use-damage frame damage during animations, no-fading-destroyed-argb for workspace-fly-out, Anime4K untracked runner wiring, full XDamage interaction.
8. **Damage/opacity/redirection**: config has `use-damage=true`, `unredir-if-possible=true`, `detect-client-opacity=false`, `fading=false`; rwm sets no own-window `_NET_WM_WINDOW_OPACITY`; only class/visual-driven XRender alpha. Exact compositor interactions unverified in live session; Picom blur/glass source is renderer back buffer `r->back_image` with damage expanded by blur_size.
9. **Untracked Picom patch**: `anime4k.c/.h` exist only untracked; if Picom is rebuilt/changed externally, compatibility must not assume them part of a committed upstream; external refs must remain untouched in this task.

## Phase 2 pre-planning deep audit (W11/W12, read-only; 2026-12-28)

### Liquid-glass shader math and FBO passes (W11; sources under `/home/hi/Projects/picom/src/backend/gl/`)

- **Uniforms** (`gl_common.h:43–57`): strength (int), aberration (float), distance (int), zoom (float), saturation, anchor (vec2), anchor_mouse, curve x1/y1/x2/y2, source_scale (0.5 dual-kawase / 1.0 no-dk), dual_kawase_scale, blur_gradient_enabled.
- **Bezier** (`blur.c:1025–1041`): 5-iteration Newton-Raphson inverse on x, clamp [0,1], cubic y; standard polynomial; derivative guarded with `max(dx, 1e-4)`.
- **Edge warp/fisheye** (`blur.c:1060–1105`): mask coord centered, rounded SDF gives `distance_to_edge = max(-rounded_sdf,0)`; `edge_progress = bezier(clamp(1 - smoothstep(0,distance,distance_to_edge),0,1))`; radial direction `centered/max(|centered|,1e-4)`; `uv += -radial_dir * edge_progress * strength * 3.6 * pixel_norm / (2*scale)`; aberration offset uses same direction * aberration * pixel_norm/(2*scale).
- **8-tap sampling** (`blur.c:998–1053`): perturbed uv; tap weights `[1,2,1,2,1,2,2,1]/12`; red sampled at +aberration, base at center, blue at -aberration; alpha from base; saturation `mix(vec3(luma), rgb, saturation)` with luma coefficients `(0.2126,0.7152,0.0722)`; final `color * opacity * mask_factor()`.
- **Noise** (`shaders.c:275–349`): 2D simplex snoise; `p=uv*scale`, `r=snoise(p)`, `a=snoise(-p)*90deg`; `uv += radius*r*vec2(cos(a),sin(a))`; defaults radius 0, scale 0.005.
- **Dual-kawase**: config strength 6 -> iterations 3, offset 2.50, min_radius 32, expand 49 (`backend_common.c:278–320`). Downsample/upsample passes; intermediate FBO stores `GL_ONE/GL_ZERO`, final composite premultiplied `GL_ONE/GL_ONE_MINUS_SRC_ALPHA`. Pyramid levels half-res; `blur_textures/blur_fbos` (`blur.c:9–65`, `757–823`).
- **No-dual-kawase / standalone glass** (`blur.c:239–296`, `521–585`, `639–664`): `liquid-glass-no-dual-kawase` sets `dual_kawase_scale=0`, `source_scale=1.0`, samples source directly through glass shader; full-res `glass_texture/glass_fbo` only for non-liquid-glass blur method + glass overlay (kernel blur → glass pass).
- **Formats/samplers** (`gl_common.c:1267–1289`, `1050–1056`): pyramids RGBA16 (high) or RGBA8; mask RGBA8/R8 with default 1×1 0xff; BLUR linear clamp-to-edge, EDGE nearest clamp, BORDER nearest clamp-to-border zero, REPEAT nearest, REPEAT_SCALE linear repeat.
- **Mask/corner alpha** (`shaders.c:86–129`): mask sampled relative to source; corner radius applies SDF anti-aliased rounding to mask; optional inverted mask; mask factor multiplied into output.
- **Backdrop/damage** (`damage.c:121–159`, `349–400`; `renderer.c:478–496`; `command_builder.c:369`; `blur.c:1507–1513`): no explicit readback; source is `r->back_image`; `use_damage` uses `buffer_age` layout diff, expands blur damage by `blur_size`, culls commands; changes in glass strength/aberration/distance/zoom/zoom-follow-mouse/anchor/blur-gradient force full damage; no-damage renders full screen. Spot-check of `blur.c:1507–1513` (2026-12-28) confirms intermediate resize uses `max(blur_expand, ceil(strength*3.6), noise_radius)` for glass contexts, not the sum of those terms (dual-kawase strength 6 has `expand=49`).
- **Config-to-runtime** (`picom.c:820–876`, `config.c:648–746`, `win.c:1770–1864`, `config_libconfig.c:856–959`): `blur-method=dual_kawase` + `liquid-glass=true` → fused `BLUR_METHOD_LIQUID_GLASS` context. Per-window `glass_scale = screen_scale * (min_scale + (1-min_scale)*clamp(window_scale,0,1))`; `screen_scale=min(root_w/1920, root_h/1080)`, `window_scale=(w/1920+h/1080)/2`. Focus/unfocus defaults scaled by glass_scale for strength/aberration; distance scaled by screen_scale only; zoom focus 0.95/unfocus 0.98; 4 params interpolate over 200 ms with curve `(0.5,0,0.5,1)` (authoritative config); defaults in `config.c` differ for undisturbed config (strength 100/50, aberration 0/0, distance 100/50, zoom 0.96/0.98, min-scale 0, saturation 1, curve `(1,0.1,1,0.1)`, transition curve `(0,1,1,1)`). Per-rule overrides parsed include `liquid-glass-strength`, `-aberration`, `-distance`, `-zoom-focus/unfocus`, `-zoom` (sets both), `-zoom-anchor`, `liquid-glass-no-dual-kawase`, `blur-gradient-*`, `blur-opacity`. Focused rule uses strength 100/aberration 50/distance 80/zoom 0.95; unfocused 60/25/30/0.98.

### Transitions, presets, C2 rules, workspace zoom (W12)

- **Transition curve** (`src/transition/curve.c:27–83`): cubic-bezier control-point conversion `cx=3*x1, bx=3*(x2-x1)-cx, ax=1-cx-bx`; Newton 8 iters threshold 1e-7 with bisection fallback; clamped y. Config `liquid-glass-transition-duration=200`, `transition-curve=(0.5,0.0,0.5,1.0)` (verified authoritative config); default `(0.0,1.0,1.0,1.0)` in `config.c:713`.
- **Per-window glass transition** (`wm/win.c:1771–1865`): animates strength, aberration, distance, zoom from focus/unfocus targets on focus change; duration in ms; elapsed accumulated via draw-callback delta `delta_t` (`picom.c:1963–1969`, `1881–1886`; `win.c:1882–1883`).
- **Triggers/presets** (`config.h:66–98`, `config_libconfig.c:370–379`, `data/animation_presets.conf`): 11 triggers (show, hide, increase/decrease-opacity, open, close, size, position, color, workspace-fly-in/out) + geometry alias; presets disappear, appear, slide-in/out, fly-in/out, geometry-change, workspace-fly-in/out with cubic curves/knobs and outputs offset/scale/crop/opacity/blur-opacity/shadow (15 script outputs `win.h:305–326`).
- **Animation rule accumulation**: per-trigger animation selection in `set_animation()` (`config_libconfig.c:301–318`) is first-match/first-set while window option rules fold all matches with later rules overriding explicit fields; suppressions parsed to trigger bitmask (`385–440`). `_NO_ANIMATION@ != 1` is arbitrary X property match, not a builtin.
- **C2 atoms** (`c2.c:230–261`): pid, x/y/x2/y2, width/height, widthb/heightb, border_width, fullscreen, override_redirect, argb, focused, group_focused, wmwin, bounding_shaped, rounded_corners, window_type, name, class_g, class_i, role, urgent + arbitrary property lookup. Operators exact/inequality/contains/starts/wildcard/PCRE/exists.
- **Workspace zoom branch** (`picom.c:149–188`, `1906–1935`; `wm/win.c:1957–2013`; `common.h:211–217`): zoom via bezier; Unix socket `/tmp/picom-<display>.sock` plus `--zoom` CLI; `zoom-follow-mouse=false`; workspace switch maps MAPPED→UNMAPPED to workspace-fly-out, UNMAPPED→MAPPED to workspace-fly-in; active flag resets after 2 quiet frames.
- **Remaining unverified**: saved-image-blend geometry-change compositing; exact use-damage animation-frame region; no-fading-destroyed-argb for workspace-fly-out; parser edge cases/typo tokens; XDamage extension interaction.

## Phase 1 classification summary (Picom/effects)

- rwm X11 surfaces exposing Picom hooks via WM_CLASS/override-redirect/XRender: **X11-specific / shared-candidate for surface roles**.
- Class-based rules in authoritative config mostly map to rwm classes (`dwm`, `dwm-clock-ex`, `finder`, `clipboard`, `notification`, `dwm-dock-panel`, `dwm-dock-icons`, `dwm-finder-marker`, `state-notify`) with noted gaps (trigger class, window_type mismatch, MPRIS classes).
- Liquid-glass/embedded shader behavior: **needs-change** for any Wayland/unified port; no implementation at this gate.
- External Picom remains X11 compositor by user constraint; no changes made.
