# W01 — X11 client/monitor state

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d4338069cffeEYNc3H0IS4CbUi`
- Mode: read-only; no writes, no git mutations, no builds
- Scope: `/home/hi/Projects/rwm/src/wm.rs`, `tree.rs`, `main.rs` and closely related state files
- Status: completed; report integrated

## Evidence summary

- Monitor state: `Monitor` struct `wm.rs:740–781` fields rect, wx/wy/ww/wh/by (work area+bar), tree, gaps, `tagset:[u32;2]`, per-monitor selection, bar/dock windows; `Wm.monitors: Vec<Monitor>` `wm.rs:979`; `main.rs:62–77` `monitor_rects()` queries RandR `get_monitors`, fallback single screen; `init_randr()` `wm.rs:1868–1876` selects SCREEN/CRTC/OUTPUT change events but worker found **no RandR notify handler in handle()** (static after startup). Classification: static geometry shared-candidate; dynamic RandR needs-change/gap.
- Client lifecycle: `manage()`/`manage_on()` `wm.rs:5513–5790` reads WM_NORMAL_HINTS, WM_TRANSIENT_FOR, `_NET_WM_WINDOW_TYPE`, `_NET_WM_PID`, `_NET_WM_STATE`, WM_HINTS, WM_CLASS, strut, role; assigns monitor (initial_mon > transient parent > pid > pointer > selmon); builds tree/floating + EWMH properties. `unmanage()` `wm.rs:5792–5828` removes client/tree/edge zones, arranges, PiP cleanup. `scan_existing_windows()` `wm.rs:2155–2232` adopts startup root children preserving `_NET_WM_DESKTOP` and `_RWM_MONITOR`.
- Focus/stack: `focus()` `wm.rs:4815–4900` border, focus hints, revert to root, clears urgency; `focus_in()` `wm.rs:9335`; `next_stack_seq()` `wm.rs:2338–2341`; `apply_layout()` restack by `stack_seq` `wm.rs:3322–3342`.
- Fullscreen: `toggle_fullscreen()` `wm.rs:12801–12826`; `toggle_fullscreen_for()` `wm.rs:12879–12951` saves geom/floating, sets fullscreen, fills monitor, hides floating (`fs_hidden`), restores state; `apply_layout()` fullscreen geometry/map rules `wm.rs:5217–5361`.
- Maximize: state `maximized_horz/vert` `wm.rs:686–687`, EWMH handler `apply_maximize_request()` `wm.rs:10758`, state sync `wm.rs:12828–12877`; worker found no ToggleMaximize action in `keys.rs:57–100`: partial.
- Minimize/iconify: `iconify()` `wm.rs:5163–5174`; `deiconify()` `wm.rs:5178–5215`; keys `Super+H` / `Super+Shift+H` `keys.rs:352–359`: shared-candidate.
- Floating: `togglefloating()` `wm.rs:12729–12782`; `floating_geometry()` `wm.rs:385–444`; `wants_floating()`/`should_apply_float_policy()` `wm.rs:566–591`.
- PiP wallpaper: `is_pip_window()` `wm.rs:2903–2920` (WM_WINDOW_ROLE or utility + name); flags `pip_wallpaper/sticky/skip_taskbar/skip_pager/below` `wm.rs:682–690`; bridge lifecycle fields `wm.rs:1137–1144`; fills monitor `wm.rs:5641–5648`; browser PiP automation via XTest/D-Bus referenced elsewhere.
- Dock state: `Monitor.dock: DockPane` `wm.rs:780`; `dock.rs:387–463`; `dock_reveal()` `wm.rs:5748`; config `DOCK_APPS` `config.rs:25–63`.
- EWMH/ICCCM: `Atoms` 60+ atoms `wm.rs:894–964`; `setup_ewmh()` `wm.rs:1992–2056`; property handlers `wm.rs:10328–10760`; hints parsing `wm.rs:2659–2740`; strut read `wm.rs:2752`; worker states strut is **not applied** to workarea (no `update_workarea` found): needs-change/gap.
- Tags/workspaces: 5 tags `keys.rs:8`; `Monitor.tagset/curtag/prevtag` `wm.rs:751`; `view()` `wm.rs:12953–13020`; `tag()`/`toggletag()` `wm.rs:13069–13153`; EWMH desktop mapping `wm.rs:2301–2311`, `2807–2815`.
- Restart/persistence: `Wm.restart` `wm.rs:1234`; `main.rs:170–176` shutdown+exec; `Action::Restart` `wm.rs:11192–11194`; no tag/workspace state persistence, clients re-adopted via properties: partial.
- Key state fields to preserve per worker: Monitor(rect,tree,tagset[2],seltags,curtag,prevtag,gaps,sel,showbar/showbars,dock); Client(win,tags,mon,floating,float_override,geom,fullscreen,maximized_horz/vert,hidden,fs_hidden,sticky,pip_wallpaper,saved_geom,stack_seq,hints,strut); Wm(selmon,gaps_enabled,monitors,clients).

## Orchestrator verification corrections

- **RandR handler exists**: worker stated no RandRNotify handler/static monitors. Verified `Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_)` calls `self.updategeom()?` (`wm.rs:9779–9781`); `updategeom()` (`wm.rs:4482+`) adds/removes monitors, creates/destroys per-monitor UI, and moves clients. Not a gap as reported.
- **Struts are applied**: worker stated strut read but not applied / no `update_workarea`. Verified `read_strut()` (`wm.rs:2752–2767`), cached `Client.strut` updated on manage (`wm.rs:5724`) and `PropertyNotify` (`wm.rs:10205–10212`), `update_workarea()` (`wm.rs:4714–4743`), and strut application in `work_area_for_monitor()` (`wm.rs:4745–4795`).
- Remaining caveats: per-monitor tag ownership and client state are implemented in X11 today; classification is evidence-only. Maximize/no-toggle-key and restart/no-persistence remain partial per worker.
