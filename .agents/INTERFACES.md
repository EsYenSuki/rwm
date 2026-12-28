# Interfaces inventory — Phase 1 observed surfaces (interface design pending)

Status: observed interfaces recorded; **interface design pending** future gated phases, no interface design decisions were made. Phase 1 found no existing unified cross-backend interface layer on this branch: X11 modules are concrete, rendering has an internal dispatch shim, and external Wayland refactor work exists only in separate dirty repos.

## Existing cross-module boundaries (X11 baseline)

- **Layout/tree**: `src/tree.rs` exposes `Node::{Leaf, Split}`, `Rect`, `Gaps`, `insert/insert_in_gap/insert_at_edge/remove`, `layout`, `resize_edges`/`resize_rect`/`resize_tiled`, `split_for_drop`, `append`, `prepare_for_drag`; `Window` is a type alias to `x11rb::protocol::xproto::Window` (`tree.rs:280–288` etc.).
- **Config**: `src/config.rs` compile-time `pub const` constants for gaps/borders, dock geometry/animation timings, clipboard, dim/DPMS, clock/audio visualizer, Vulkan/EGL flags, spawn/app lists; `README.md:50` states there is no runtime config format. `src/keys.rs` static `bindings() -> Vec<Key>` with `Key { mods, keysym, action }` and 32 `Action` variants (`keys.rs:57–107`).
- **WM core**: `src/wm.rs` owns `Wm` state (`Monitor`, `Client`, tags, caches, event loop), property/EWMH atoms (`wm.rs:894–964`), window class/property updates, and input/event dispatch; `src/main.rs` initializes X11 connection (`x11rb` + Xlib), RandR monitor rects, and restart exec (`main.rs:170–176`).
- **IPC/control surfaces**:
  - Unix-domain socket JSON-lines bridge in `src/rwm_bridge.rs`: path `$XDG_RUNTIME_DIR/rwm-bridge.sock` else `/tmp/rwm-bridge.sock` (`rwm_bridge.rs:106–109`); outbound query `{"type":"query"}`, inbound `youtube_state`, outbound `set_volume` (`rwm_bridge.rs:146`, `172`, `199–202`); reconnect thread.
  - D-Bus (zbus): NetworkManager WiFi/status (`status.rs:9,494,520,833`), `org.freedesktop.Notifications` service (`notification.rs:23–27`, `181`, `239`), MPRIS2 player property/control (`mpris.rs:11–12`, `124`, `141`).
  - No stdin/stdout WM control protocol and no HTTP server; CLI only accepts `--vulkan` and launch commands (`main.rs:80–95`).
- **UI/shared center window boundary**: per-monitor `barcenterwin` is shared by bar clock, Finder, clipboard, notifications/history, and OSD; ownership/class state machine `CenterKind` (`wm.rs:867+`, `set_bar_class` `wm.rs:4356–4378`, `sync_center_class`) changes WM_CLASS to `dwm`, `finder`, `clipboard`, `notification`/`notify`, `notification-history`/`notify`, or `state-notify`. `Finder`/`Clipboard`/`Notification`/OSD code all render into this center window or related override-redirect surfaces.
- **UI overlay surfaces**: `Monitor` fields `barwin`, `bartitlewin`, `barkbwin`, `barrightwin`, `barcenterwin`, `barclockwin`, `mpris_markerwin`, `finder_markerwin`, `dock.{trigger,bg,icons}` (`wm.rs:740–782`, create at `wm.rs:3190–3645`). Tray is XEMBED host at `_NET_SYSTEM_TRAY_Sn` (`tray.rs:1–513`).
- **Rendering/backend dispatch**: `src/gl.rs` `RenderSurface::{Egl(EglSurface), Vulkan(VkSurface)}`; `src/gl_api.rs` ~593 lines proxy dispatch on `VULKAN_ACTIVE` to `::gl::*` or `vk_render::*`; `src/vk.rs` creates exportable DMA-BUF image and imports to X11 via DRI3 pixmap/XRender picture (`vk.rs:366`, `448–464`); `src/vk_render.rs` maps GL-compat subset to Vulkan with SPIR-V shaders (`src/shaders/quad.vert`/`.frag`, GLSL 450 source compiled offline); `src/egl.rs` EGL 1.5 X11 pixmap surface. Presentation consumes X pixmaps/XRender; `gl_api.rs:577–587` routes ReadPixels only through GL.
- **Input interfaces**: X11 passive key/button grabs on root (`wm.rs:2059–2080`, `2235–2254`), XKB group-aware key translation (`wm.rs:2125–2145`), Xlib/XCB event loop plus `input`/libinput touchpad gesture polling multiplexed in `wait_event_with_touchpad` (`wm.rs:11332–11394`), XI2 button selection on tray window (`wm.rs:1696–1708`), XTest fake key injection (`wm.rs:7638`), modal async keyboard/pointer grabs for finder/clipboard (`wm.rs:6519`, `6793`).
- **Effect hooks in UI paths**: XRenderComposite/fade ramps (`drw.rs` `map_picture`/`composite_argb_faded`/`blend_picture_faded` per W06), SIMD soften (`simd.rs:380–444`), GL bloom (`gl.rs:46–88` shaders, `719–972` passes), Vulkan zero-copy presentation (`vk.rs:448–464`).

## Picom-visible interface (external compositor; read-only evidence)

- **X11 window selectors**: WM_CLASS values set by rwm:
  - `dwm` on bar sections and bar center in normal state (`wm.rs:3175–3190`, `3252–3309`);
  - `dwm-clock-ex` on ARGB input-transparent clock text window (`wm.rs:3330–3381`);
  - `dwm-mpris-volume-marker` (and class `dwm-mpris-volume-marker-larg` on hover) on 24×16 root-visual marker (`wm.rs:3384–3427`, `9099–9120`);
  - `dwm-finder-marker` on 38px ARGB/root marker (`wm.rs:3429–3482`);
  - `dwm-dock-panel` on dock ARGB background, `dwm-dock-icons` on dock ARGB icon window (`wm.rs:3568–3624`); `dwm-dock-trigger` is WM_NAME only on InputOnly trigger (no WM_CLASS set);
  - shared center `barcenterwin` switches WM_CLASS bytes among `finder\0finder\0`, `clipboard\0clipboard\0`, `notification\0notify\0`, `notification-history\0notify\0`, `state-notify\0state-notify\0`, `dwm\0dwm\0` (`wm.rs:4356–4378`);
  - tray icons are client XEMBED windows, not rwm-set classes.
- **Observed property gap**: rwm does not set `_NET_WM_WINDOW_TYPE`, `_NET_WM_STRUT`/`_STRUT_PARTIAL`, or `_NET_WM_STATE_SKIP_*` on its own bar/center/dock/marker surfaces; Picom rules matching `window_type='notification'`, `'popup_menu'`, `'dnd'`, `'dropdown_menu'`, `'state-notify'` etc. therefore do not all correspond to any rwm-set property (except client windows managed by rwm).
- **Picom rule/config interface** (read-only authoritative `/home/hi/.config/AnDWM/scripts/picom.conf`):
  - top-level effects: EGL backend, vsync, dithered-present, shadows, frame-opacity, corner-radius, dual_kawase blur strength 6, liquid-glass parameters, damage tracking, unredir-if-possible;
  - rule block matches `class_g`, `class_i`, `window_type` / `_NET_WM_WINDOW_TYPE_*` / `popup_menu` / `dropdown_menu` / `dnd`, `focused`, `fullscreen`, `role`, compound `||`/`&&`/`!`;
  - rule folding: every matching rule is folded; later rules override earlier ones for explicitly set fields (`c2_condition_list_foreach_rev`, `win_maybe_options_fold`); sentinel values (-1/NaN/tristate unknown) fall through;
  - animations declared per rule with triggers `open`, `close`, `show`, `hide`, `geometry`, `workspace-fly-in/out` and presets `appear`, `disappear`, `fly-in`, `fly-out`, etc., with suppressions;
  - liquid-glass options: strength/distance/aberration focus/unfocus defaults, zoom, min-scale, saturation, curve, transition duration/curve; per-rule overrides via `liquid-glass-*` fields and `liquid-glass-no-dual-kawase=true`.
- **Picom implementation interface (W09)**: GL 3.3+/GLSL 330 embedded shader strings; FBO ping-pong/pyramid textures; multi-texture units; `GL_EXT_EGL_image_storage`; simplex-noise `perturb()` (`shaders.c:275–349`); SDF rounded mask template (`shaders.c:86–129`); Bayer dithering (`shaders.c:250–273`); liquid-glass shader generated in `blur.c` (`FRAG_SHADER_UP` ~884+, `gl_dual_kawase_blur` ~217–513, standalone `gl_glass_pass` ~515+); no external shader file (`SHADER_PATH=none`); Anime4K multi-pass runner untracked/disabled.

## Wayland interfaces observed only in external refactor dirs

- **rwm-bk `src/core/`**: backend-neutral `geometry::{Rect,Gaps,...}`, `tree::{Node,LeafId=u32,...}`, `floating`, `tags::{TagState,...}`, `keymap::{Action, bindings, wayland_extra_bindings}`, `gesture`, `rules::{Matcher,Rule,EffectOptions,resolve_rules}`, `ui_inventory`, placeholder `scene`; doc at `core/mod.rs:1–9`.
- **rwm-bk Wayland/Smithay**: `wayland/mod.rs` exports nested `run` (winit), native `run_drm`, `probe_drm`; Smithay `XdgShellState`, `XdgShellHandler` (`map_toplevel`), XWayland `XwmHandler` (`map_x11_window`), `DmabufState`, `ShmState`, output management, pointer/keyboard seat dispatch (bindings dispatch), data-device clipboard; protocol gaps listed in `BLOCKERS.md`.
- **rwm-bk-2 Wayland/Smithay**: vendored Smithay `0.7.0` + `RWM-PATCHES.md`; native `DrmCompositor`/GBM/libseat/libinput, `wp_tearing_control_v1` global + `tearing.rs`, `drm_probe` capability ioctl, `DrmCompositor` `ALLOW_PRIMARY_PLANE_SCANOUT_ANY` direct scanout, multi-output/per-monitor state (`state.rs`, `monitor.rs`, `layout.rs`, `handlers.rs`), UI/effects modules (`bar.rs`, `finder.rs`, `notify.rs`, `clipboard.rs`, `sni.rs`, `tray_menu.rs`, `effects.rs`, `backdrop_pipeline.rs`, `animation_curve.rs`, `window_animation.rs`, `wallpaper.rs`, `screencopy.rs`, `control.rs`, `dock.rs`, `workspace.rs`), vendor protocol coverage listed in `ARCHITECTURE.md`.

## Open interface questions (evidence gaps, not designs)

- How shared center window classes/state machine map to Picom rules that test window types rather than classes (notably `window_type='notification'` and `dwm-dock-trigger` class).
- Full Picom glass/FBO/transition math beyond the line ranges inspected; how `workspace-fly-in/out` and zoom branch features are intended to interact with rwm animation vocabulary.
- Whether/how external `rwm-bk`/`rwm-bk-2` interfaces relate to this branch; no code copied or modified, no decision taken.
- No runtime config or generic WM IPC exists today; any schema/control protocol is a gated future design question.
