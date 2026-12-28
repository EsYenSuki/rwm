# W03 — X11 input

- Model: `local/PSU-LLM2/psu-qwen` (non-OpenAI)
- Session: `ses_d43380697ffeQxiruYS23AN8nb`
- Mode: read-only
- Scope: `/home/hi/Projects/rwm/src/keys.rs`, `main.rs`, input handlers in `wm.rs`
- Status: completed; report integrated

## Evidence summary

- `src/keys.rs`: 32-action `Action` enum lines 57–100; static `Key {mods,keysym,action}` lines 103–107; `tag_keys()` 111–136, `window_keys()` 148–166, `bindings()` 170–435; media keys mods=0 lines 175–197; many machine-specific spawn paths (`keys.rs:201`, etc.). Keymap data/internals are generic; X11 keysym import line 1.
- `src/wm.rs` key grabbing `grab_keys()` ~2059–2080: root passive grabs with ASYNC, LOCK_MASK/MOD2_MASK variants; `event_keysym()` ~2125–2145 via Xlib `XkbLookupKeySym` honoring active group; MappingNotify refresh ~2098–2115.
- Repeat handling: `WindowKeyState` ~245–298 tracks held direction keys independent of X autorepeat to allow diagonal move/resize at 60 Hz.
- XKB: `init_xkb()` ~1879–1931 (extension 1.0, group state events); XkbState/Map/NewKeyboard notify handlers ~9760–9778 update `kbstr`/keysyms.
- Pointer buttons: `grab_buttons()` ~2235–2254 grabs Button1/Button3 with MOD_4 variants; ButtonPress handler ~10084–10144: MOD4+B1 move (`movemouse`), MOD4+B3 resize (`resizemouse`), B1 on edge zone resize; Button2 unhandled per worker. MotionNotify ~10169–10188 routes dock/notification/MPRIS drag or monitor activation; root POINTER_MOTION not selected (~1413–1418).
- Focus-follows-mouse: `EnterNotify` ~9955–10032; always on; pointer_grabbed guard and ~120 ms `focus_hold_until`.
- Pointer drag: `drag_pointer()` ~12209–12289 uses async pointer grab, ~16 ms `DRAG_FRAME` throttle, deferred keybinds; `movemouse()` ~12287–12385 uses `tree.prepare_for_drag` + `tile_at`; `resizemouse()` ~12390–12436 uses `resize_tiled` for tiled/edge.
- Modal grabs: keyboard grabs for clipboard/finder ~6519/~6793 async at root; `finder_grabbed`/`clipboard_grabbed` state ~6813/~6539.
- XI2: only XI2 button press selection on tray window ~1696–1708 and handler ~9559–9570; no XI2 device/touch monitor.
- XTest: `xtest_fake_input()` ~7638 and version check ~7432 for browser PiP automation; no XRecord.
- Media actions: ~11109–11146 spawn `pactl`/`light`.
- Touchpad: libinput crate `input 0.10.0`; `init_touchpad()` ~11418–11439; 3-finger swipe Begin/Update/End ~11489–11550; `wait_event_with_touchpad()` ~11332–11394 multiplexes X11/libinput/clipboard/Vulkan frame FDs. No touch/tap/pinch per worker.
- Worker classified keyboard framework/actions/WindowKeyState as shared-candidate; X11 grabbing/XKB/XI2/XTest/EnterNotify/drag event handling as X11-specific; libinput swipe partial; no pointer confinement found.

## Orchestrator caveats

- Worker's "no scroll wheel handling whatsoever" is too broad: no root Button4/5 wheel grab/handler was found in `wm.rs` (verified grep), but widget-local wheel/scroll state exists (`CLIPBOARD_WHEEL_STEP` `config.rs:204`, `CLIPBOARD_SCROLL_MS`; MPRIS scrolling title fields `wm.rs:1145–1152`, `update_mpris_scroll`). Describe as root scroll gap + widget-local wheel features.
- Verified actual `drag_pointer()` definition at `wm.rs:11209`, not `12209`; `movemouse`/`resizemouse` lines at 12287/12390 as reported.
- Keep classifications as evidence-only; no architecture decisions.
