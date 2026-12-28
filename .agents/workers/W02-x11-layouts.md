# W02 — X11 layouts and policies

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d4338069bffeAZXyyf6KwkyYdf`
- Mode: read-only
- Scope: `/home/hi/Projects/rwm/src/tree.rs`, `wm.rs`, `config.rs` layout/policy functions
- Status: completed; report integrated

## Evidence summary

- Binary split tree `Node::{Leaf(Window), Split{side_by_side, ratio, first, second}}` (`tree.rs:280–288`); `layout()` (`tree.rs:368`) respects visible leaf set, hidden leaves give space to sibling; `Rect::split` (`tree.rs:22`); `insert()` (`tree.rs:415`) uses `DWINDLE_DEFAULT_SPLIT_SHARE=0.5` (`config.rs:255`); `insert_in_gap()` (`tree.rs:471`) three-node chain; `insert_at_edge()` (`tree.rs:585`) wraps tree; `remove()` (`tree.rs:652`) sibling absorbs; `resize_tiled()` (`tree.rs:1065`) path-based ratio planning (`apply_axis` ~937, `apply_plan` ~1002, `rescale_subtree` ~680); `prepare_for_drag()` (`tree.rs:330`) rebalances.
- Split/placement policy: `split_for_drop()` (`tree.rs:1098`) splits L/R if `w > h * DWINDLE_SPLIT_WIDTH_MULTIPLIER` (default 1.0, `config.rs:251`), else T/B; pointer half chooses order; `append()` (`tree.rs:1109`) fills empty tree; spawn placement via `manage_on()` (`wm.rs:5605–5631`) uses tile under cursor or append.
- Gaps: `Gaps{oh,ov,ih,iv}` (`tree.rs:67`); defaults all 14 (`config.rs:220–227`); `SMARTGAPS=false` (`config.rs:218`); gaps toggle `wm.gaps_enabled` (`wm.rs:1166`); `tree::inset()` (`tree.rs:269`).
- Resize/move: `resize_edges()` (`tree.rs:88`) outer-third zones; `resize_rect()` (`tree.rs:243`) min 1 px; `resize_tiled()` supports two-axis (`tree.rs:1084–1088`); keyboard move/resize `wm.rs:12496`, `KEYBOARD_MOVE_STEP=20`, `KEYBOARD_RESIZE_STEP=20`, `KEYBOARD_REPEAT_STEP=4` (`config.rs:243–247`); drag `resizemouse()` `wm.rs:12390`, `DRAG_FRAME=16ms` (`wm.rs:86`; note worker cites `11209` for drag_pointer while W03 cites `12209`—verify line).
- Floating/transient/dialog/fixed-size policy: `wants_floating()` `wm.rs:563–582` (dialog/utility/toolbar/menu/dropdown/popup/tooltip/notification/splash, transient, modal, fixed size); `has_fixed_size()` `wm.rs:535–541` + `FLOAT_FIXED_SIZE=true` (`config.rs:148`); `fullscreen_sized()` `wm.rs:547–556` ≥90% work area forces tiled; `floating_geometry()` `wm.rs:385–444` consumes WM_NORMAL_HINTS/requested_pos/gravity; `constrain_size()` `wm.rs:456–499`; `float_override` `wm.rs:659` via Super+W; popup menus skip work-area clamp (`wm.rs:5658–5664`).
- Spawn/monitor placement: `spawn()` `wm.rs:1267–1271` shell; `spawn_command()` `wm.rs:1243` setsid/setpgid; monitor selection `wm.rs:5548–5573` initial_mon, transient parent, `_NET_WM_PID` notification monitor, pointer monitor fallback.
- Monitor transfer: `sendmon()` `wm.rs:13383`, `tagmon()` `13372`, `dirtomon()` `13350`, RandR handler `handle_randr()` `wm.rs:4480+`.
- Zoom: `zoom()` `wm.rs:13260–13296` swaps focused tiled window to front/master; floating no-op.
- Edge zones/cursors: 8 InputOnly BUTTON_PRESS windows per client `wm.rs:5668–5688`; `edge_zones()` `tree.rs:127`, `corner_zone_rows()` `tree.rs:200`, `shape_corner_zone()` `wm.rs:5413`; named cursor loading `ResizeCursors` `wm.rs:717–737`; fullscreen hides zones `wm.rs:5371–5379`.
- Tags: `tagset/prevtagset` arrays per monitor, `seltags`; window `tags: u32` `wm.rs:650`; visibility `wm.rs:2323`; EWMH atoms `_NET_*`; sticky/fullscreen map rules `wm.rs:2360`.
- Classifications: tree algorithms/gaps/policy/monitor transfer/zoom/tags = shared-candidate; spawn placement/X11-specific geometry/EWMH/cursor/X grabs/apply_layout = X11-specific; edge zones+drag = partial.

## Orchestrator caveats

- Verified actual `fn drag_pointer` at `wm.rs:11209`; W02's `11209` citation was right and W03's `12209`/`grab_pointer` grouping was imprecise.
- RandR monitor add/remove function is `updategeom()` (`wm.rs:4482+`), reached from `RandrScreenChangeNotify`/`RandrNotify` (`wm.rs:9779–9781`), not `handle_randr`; it does update monitors/clients when geometry changes.
- `tree.rs` imports `x11rb::protocol::xproto::Window` as a type alias; otherwise pure geometry/tree.
- `manage_on()` monolithic `wm.rs:5520–5790`; `wm.rs` X11 event handling heavy.
