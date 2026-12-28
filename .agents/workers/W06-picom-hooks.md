# W06 — Picom-facing hooks in rwm

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d43380685ffexI3tI70Y1Co0yY`
- Mode: read-only
- Scope: rwm X11 window classes/atoms/hints/surfaces/effect hooks only (no external Picom reads; external analysis owned by W09 after user gate confirmation)
- Status: completed; report integrated into `../PICOM_COMPATIBILITY.md` and `../ARCHITECTURE.md`

## Evidence summary

- **Bar windows (7/monitor, override-redirect)**: opaque tag/title/right sections use root visual, WM_CLASS `dwm\0dwm\0` via `set_bar_window_class` (`wm.rs:3175–3190`, windows created `3190–3248`); center window `barcenterwin` ARGB when available (`3252–3309`), initially class `dwm`; separate clock text window `barclockwin` ARGB + empty input XShape, WM_NAME/WM_CLASS `dwm-clock-ex` (`3330–3381`); MPRIS marker 24×16 root visual, WM_NAME/class `dwm-mpris-volume-marker` (`3384–3427`; hover class `dwm-mpris-volume-marker-larg` via `wm.rs:9099–9120`); Finder marker 38px root/white, empty input shape, WM_CLASS `dwm-finder-marker` (`3429–3482`); dock InputOnly trigger 1×1 WM_NAME `dwm-dock-trigger` (`3499–3526`; no WM_CLASS set).
- **Dock pane (3/monitor, override-redirect)**: trigger; ARGB background `dock_bg` WM_CLASS `dwm-dock-panel` (`3546–3583`; comment says class chosen for Picom rule and to avoid dimming wash); ARGB `dock_icons` WM_CLASS `dwm-dock-icons` (`3588–3624`); all mapped on trigger entry.
- **Shared center window classes**: `CenterKind` (`wm.rs:867+`) and `set_bar_class` (`wm.rs:4356–4378`): `dwm\0dwm\0`, `finder\0finder\0`, `clipboard\0clipboard\0`, `notification\0notify\0`, `notification-history\0notify\0`, `state-notify\0state-notify\0` (OSD, `wm.rs:11051`). Finder/clipboard/notification/OSD reuse center; central `sync_center_class` refreshes.
- **Tray**: XEMBED `_NET_SYSTEM_TRAY_Sn` host (`tray.rs`), 32-bit ARGB visual for embedded icons (`tray.rs:37,75,87–108`); icon windows reparented; client click events forwarded.
- **Atom/property gaps (verified)**: rwm's own bar/center/dock/marker windows set WM_CLASS/WM_NAME only; no `_NET_WM_WINDOW_TYPE`, `_NET_WM_STRUT`/`_STRUT_PARTIAL`, or `_NET_WM_STATE_SKIP_*` writes on own windows (grep confirmed only client-facing property handling). `_NET_SUPPORTING_WM_CHECK` child at `wm.rs:1994–2029`.
- **Overlays**: `popup_windows`/`overlay_windows` lists (`wm.rs:1082`, `1085`); WM manually stacks; no XDamage extension usage.
- **Effect hooks**: XRenderComposite/fade ramps (`drw.rs:700–769`, `848–894`, `899–940`, `1051–1096`); SIMD `soften_argb` (`simd.rs:380–444`); GL bloom (`gl.rs:46–88`, `719–972`); Vulkan zero-copy DRI3/DMABUF (`vk.rs:448–464`); `--vulkan` flag; EGL/X11 pixmap presentation.
- **ARGB discovery**: `bar_visual_argb()` scan (`wm.rs:1335–1391`, `1571–1579`); zero means no ARGB available, fallback root visual.
- **Classification**: own windows visible to Picom through override-redirect + WM_CLASS (`dwm`, `dwm-clock-ex`, `dwm-finder-marker`, `dwm-dock-panel`, `dwm-dock-icons`, center state classes); tray XEMBED X11-specific; XRender/GL/Vulkan effect hooks X11-coupled partial; missing EWMH type/strut/skip atoms and dock-trigger WM_CLASS need-change/gap.

## Orchestrator notes

- Verified dock trigger sets WM_NAME only (`wm.rs:3520–3526`), while authoritative Picom rules match `class_g='dwm-dock-trigger'` — recorded as compatibility gap.
- Verified center class byte strings in `set_bar_class` (`wm.rs:4356–4378`); `notification`/`notification-history` are instance names with class `notify`.
