# W11 — Deep audit: Picom liquid-glass math, FBO passes, sampling, alpha, damage

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d432d2320ffecaOT77hKTyc07D`
- Mode: read-only; no writes/builds/tests
- Scope: `/home/hi/Projects/picom` and `/home/hi/.config/AnDWM/scripts/picom.conf` (authoritative, read-only)
- Status: completed; orchestrator corrected one blur-strength-6 parameter row after source spot-check

## Verified findings

- **Shader uniforms** (`src/backend/gl/gl_common.h:43–57`): liquid_glass_strength (int), aberration (float), distance (int), zoom (float), saturation (float), anchor (vec2), anchor_mouse (int), curve x1/y1/x2/y2 (floats), source_scale (0.5 dual-kawase / 1.0 no-dk), dual_kawase_scale, blur_gradient_enabled.
- **Glass shader bezier** (`src/backend/gl/blur.c:1025–1041`): 5-iteration Newton-Raphson inverse on x, clamp [0,1], evaluate cubic y; standard cubic-bezier formula with guard `max(dx, 1e-4)`.
- **Edge warp / fisheye** (`blur.c:1060–1105`): mask coord centered on window; rounded SDF (`shaders.c` SDF structure) gives `distance_to_edge = max(-rounded_sdf, 0)`; `edge_progress = bezier(clamp(1 - smoothstep(0, distance, distance_to_edge), 0, 1))`; radial direction `centered / max(length(centered), 1e-4)`; `uv += (-radial_dir * edge_progress) * strength * 3.6 * pixel_norm / (2*scale)`; aberration offset = same directional factor * aberration * pixel_norm / (2*scale).
- **8-tap sampling** (`blur.c:998–1053`): perturbed uv; offsets with weights `[1,2,1,2,1,2,2,1] / 12.0`; red sampled at `+aberration`, green/base at center, blue at `-aberration`; alpha from base; saturation luminance mix `dot(rgb, vec3(0.2126,0.7152,0.0722))` with saturation uniform; final `out_color = color * opacity * mask_factor()`.
- **Noise** (`src/backend/gl/shaders.c:275–349`): 2D simplex `snoise`, `p = uv * scale`, `r = snoise(p)`, `a = snoise(-p) * 90deg`; `uv += radius * r * vec2(cos(a), sin(a))`; defaults radius 0, scale 0.005 (`config.c`).
- **Dual-kawase strength table** (`src/backend/gl/backend_common.c:278–320`): 20 levels; **strength 6 = iterations 3, offset 2.50, min_radius 32, expand = `(1<<3)*2*ceil(2.50)+1 = 49`** (orchestrator corrected worker's 4.25/33 row, which belongs to strength 8). Downsample/upsample offsets and expand formula `(1<<iterations)*2*ceil(offset)+1`.
- **FBO pyramid** (`blur.c:9–65`, `757–823`, `639–664`): `blur_textures`/`blur_fbos` pyramid (RGBA16 or RGBA8 depending on high format), each level half-res; final composite from level 0; optional full-res `glass_texture`/`glass_fbo` only for non-liquid-glass kernel/blur + glass path. `gl_glass_pass`/`gl_create_glass_shader` for standalone path; `liquid-glass-no-dual-kawase` sets `dual_kawase_scale=0`, `source_scale=1.0`, samples source directly.
- **Pass types** (`blur.c`): fused liquid-glass dual-kawase downsample+upsample final warp pass; non-gradient 8-tap vs gradient blend (5 texture units, levels 0..7); kernel/box/gaussian blur → glass pass; intermediate FBO writes use `GL_ONE/GL_ZERO`, final composition premultiplied `GL_ONE/GL_ONE_MINUS_SRC_ALPHA`.
- **Texture/sampler formats** (`gl_common.c:1267–1289`, `1050–1056`): pyramid PIXMAP_HIGH=RGBA16 / PIXMAP=RGBA8 / MASK=R8; default 1×1 mask 0xff; BLUR sampler linear CLAMP_TO_EDGE, EDGE nearest clamp, BORDER nearest clamp-to-border zero, REPEAT nearest, REPEAT_SCALE linear repeat.
- **Mask/corner alpha** (`shaders.c:86–129`): mask sampled relative to source; if corner radius nonzero uses SDF corner rounding and anti-aliases by dividing with `sdf.y`; inverted mask option; mask factor multiplies color/opacity.
- **Damage/backdrop capture** (`damage.c:121–159`, `349–400`; `renderer.c:478–496`; `command_builder.c:369`; `blur.c:1507–1513`): blur/glass source is renderer back buffer `r->back_image` (no explicit readback); use-damage uses buffer_age layout diff, expands blur damage by `blur_size` (`resize_width` includes `ceil(strength*3.6)` and noise radius), culls commands; changes in strength/aberration/distance/zoom/zoom-follow-mouse/anchor/blur-gradient force full damage; `use_damage=false` renders full screen.
- **Config mapping** (`picom.c:820–876`; `config.c:648–746`; `win.c:1770–1864`; `config_libconfig.c:856–959`): config `blur-method=dual_kawase` + `liquid-glass=true` creates `BLUR_METHOD_LIQUID_GLASS` fused context. Per-window glass_scale = `screen_scale * (min_scale + (1 - min_scale) * clamp(window_scale, 0, 1))` where screen_scale=`min(root_w/1920, root_h/1080)`, window_scale=`(w/1920 + h/1080)/2`; strength/aberration scale with screen_scale by focus/unfocus defaults unless per-rule override ≥0; distance scales by `screen_scale` only; zoom default focus 0.95/unfocus 0.98; all four params interpolate over `transition-duration` 200 ms with config cubic curve `(0.5,0,0.5,1.0)`. Rule overrides listed in `config_libconfig.c`. Focused rule in config: strength 100, aberration 50, distance 80, zoom 0.95; unfocused strength 60, aberration 25, distance 30, zoom 0.98.
- **Global defaults** (`config.c:700–713`): strength 100/50, aberration 0/0, distance 100/50, zoom 0.96/0.98, min-scale 0.0, saturation 1.0, curve `(1.0,0.1,1.0,0.1)`, transition duration 200, transition curve default `(0,1,1,1)`, config overrides to `(0.5,0,0.5,1)`.

## Remaining unverified/gaps

- Exact `use_damage` animation-frame damage region interaction beyond forced repaint and command culling.
- X11 XDamage extension interaction not checked in this audit.
- Performance/memory budgets, Wayland frame integration out of scope; handwriting/complete GL state audit not exhaustive.

## Orchestrator note

- Spot-checked `backend_common.c` and corrected strength-6 row in `.agents/PICOM_COMPATIBILITY.md`; config transition curve verified against authoritative file.
