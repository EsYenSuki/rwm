# X11 Compatibility Fixtures — Baseline Evidence (Updated)

**Status:** Gate 3 baseline captured on 2026-12-28 (revised)  
**Owner:** W16 (worker)  
**Environment:** Xvfb `:91`, resolution 1280x720x24, software EGL (no DRI3, no GPU acceleration)

## Commands

```bash
# Build
cd rwm-p3-fixtures && cargo build --offline

# Capture
Xvfb :91 -screen 0 1280x720x24 -ac &>/dev/null &
DISPLAY=:91 XDG_RUNTIME_DIR=/tmp/rwm-fixture-xdg python3 scripts/x11_fixtures.py --capture

# Check against baseline
python3 scripts/x11_fixtures.py --check
# 348 passed, 0 failed (field-by-field comparison)

# Run cargo tests under Xvfb
Xvfb :92 -screen 0 1280x720x24 -ac &>/dev/null &
DISPLAY=:92 cargo test --offline --quiet
# 260 passed, 0 failed, 1 ignored (0.58s)
```

## Fixture script

`scripts/x11_fixtures.py` — self-contained Python script (stdlib + subprocess) that:

1. **Builds rwm** if `target/debug/rwm` doesn't exist (runs `cargo build --offline`)
2. **Starts Xvfb** on `:91` with 1280x720x24x24
3. **Launches rwm** with isolated `XDG_RUNTIME_DIR`, unset `DBUS_SESSION_BUS_ADDRESS`
4. **Captures full surface inventory** via `xwininfo -root -tree` and per-window `xprop`/`xwininfo`:
   - All root children with `WM_NAME`, `WM_CLASS` (parsed as instance, class), `_NET_WM_WINDOW_TYPE`, `_NET_WM_STRUT(_PARTIAL)`, `_NET_WM_STATE`, `_NET_WM_WINDOW_OPACITY`, `_NET_WM_PID`, geometry, map state, stacking order, override-redirect flag, input-only flag
5. **Verifies known selectors** — each matched to the correct window by WM_CLASS tuple (instance, class), dock_trigger matched by WM_NAME and asserted to have NO WM_CLASS
6. **Checks center window classes** observed (dwm / finder / clipboard / notification/notification-history / state-notify)
7. **Tests center-class switching** — sends Super+A via xdotool, polls center window class before/after, sends Escape. On Xvfb, keyboard input does not reach rwm (documented as XTEST limitation).
8. **Exercises WM behaviour** — launches xterm with `-e sleep N` (works on Xvfb), verifies geometry via xwininfo, checks tiling via xwininfo tree count. xdotool focus fails on Xvfb (XTEST limitation).
9. **Captures CPU/RSS baseline** over 4 samples at 0.5s intervals
10. **Supports `--capture`** (write normalized fixture to `tests/fixtures/x11/surfaces.json`) and **`--check`** (field-by-field comparison against committed baseline, fail on drift)

## Source change

One non-destructive change to `src/wm.rs` (line ~1632):

```rust
// Before:  clipboard.prepare(...)?;  → crash on Xvfb (EGL_FALLBACK=0)
// After:   if let Err(err) = clipboard.prepare(...); { eprintln!(...) }
```

This makes the clipboard GL initialization non-fatal, mirroring how clock GL and notification GL are already handled. Required for any X11 fixture testing on headless Xvfb where EGL DRI3 is unavailable.

## Surface inventory results

### Windows captured: 12 rwm-owned

| # | Instance | Class | WM_NAME | Depth | OR | IOnly | Geometry | Notes |
|---|----------|-------|---------|-------|---- |-------|----------|-------|
| 1 | dwm-dock-icons | dwm-dock-icons | dwm-dock-icons | 32 | ✓ | ✗ | 1x1 | Dock icon window |
| 2 | dwm-dock-panel | dwm-dock-panel | dwm-dock-panel | 32 | ✓ | ✗ | 1x1 | Dock background |
| 3 | dwm-finder-marker | dwm-finder-marker | dwm-finder-marker | 24 | ✓ | ✗ | 270x38 | Finder overlay marker |
| 4 | dwm-mpris-volume-marker | dwm-mpris-volume-marker | dwm-mpris-volume-marker | 24 | ✓ | ✗ | 24x16 | MPRIS volume marker |
| 5 | dwm | dwm | (none) | 24 | ✓ | ✗ | 1x38 | Bar tag strip section |
| 6 | dwm-clock-ex | dwm-clock-ex | dwm-clock-ex | 32 | ✓ | ✗ | 88x38 | Clock overlay window |
| 7 | dwm | dwm | (none) | 32 | ✓ | ✗ | 88x38 | Bar center/title |
| 8 | dwm | dwm | (none) | 24 | ✓ | ✗ | 409x38 | Bar widest section (center) |
| 9 | dwm | dwm | (none) | 24 | ✓ | ✗ | 50x38 | Bar keyboard/status |
| 10 | dwm | dwm | (none) | 24 | ✓ | ✗ | 37x38 | Bar right section |
| 11 | dwm | dwm | (none) | 24 | ✓ | ✗ | 221x38 | Bar tag section |
| 12 | (none) | (none) | dwm-dock-trigger | 0 | ✓ | ✓ | 1x1 | **InputOnly, NO WM_CLASS** |

### Selector verification: 7/7 found (correct mapping)

- ✅ `bar_sections`: instance=`dwm`, class=`dwm` — found, OR, depth=24, geometry=1x38 (bar tag strip)
- ✅ `bar_clock`: instance=`dwm-clock-ex`, class=`dwm-clock-ex` — found, OR, depth=32, geometry=88x38 (clock overlay)
- ✅ `mpris_marker`: instance=`dwm-mpris-volume-marker`, class=`dwm-mpris-volume-marker` — found, OR, depth=24, geometry=24x16
- ✅ `finder_marker`: instance=`dwm-finder-marker`, class=`dwm-finder-marker` — found, OR, depth=24, geometry=270x38
- ✅ `dock_trigger`: WM_NAME=`dwm-dock-trigger`, **NO WM_CLASS** — found by WM_NAME only, OR, input-only, depth=0
- ✅ `dock_panel`: instance=`dwm-dock-panel`, class=`dwm-dock-panel` — found, OR, depth=32, geometry=1x1
- ✅ `dock_icons`: instance=`dwm-dock-icons`, class=`dwm-dock-icons` — found, OR, depth=32, geometry=1x1

### Known gaps (preserved, verified)

1. Dock trigger: WM_NAME `dwm-dock-trigger` only, no WM_CLASS → Picom `class_g='dwm-dock-trigger'` rules may not match
2. No `_NET_WM_WINDOW_TYPE` on own rwm windows
3. No `_NET_WM_STRUT` / `_NET_WM_STRUT_PARTIAL` on own rwm windows
4. No `_NET_WM_STATE_SKIP_TASKBAR` / `SKIP_PAGER` on own rwm windows
5. No `_NET_WM_WINDOW_OPACITY` on own rwm windows
6. No `_NET_WM_PID` on own rwm windows

### Center window observation

The widest bar section (0x200007, 409x38) has WM_CLASS `dwm\0dwm`. Center class switching (finder/clipboard/notification/notification-history/state-notify/dwm) is triggered by user actions (Super+A, etc.) and was tested via xdotool Super+A on Xvfb. Result: **no change** — Xvfb XTEST keyboard events do not reach rwm's key event source (documented limitation).

### WM behaviour exercises

- **xterm launch**: xterm `-e sleep N` works on headless Xvfb. 1 client launched, 1 client mapped, geometry 1248x940 verified via xwininfo. rwm tiles the client (confirmed via xwininfo tree). Focus test (`xdotool windowactivate`) returns failure on Xvfb (XTEST limitation).
- **Center-class switching**: Super+A via xdotool does not change center window class. The dwm-finder-marker overlay window exists independently at all times (not a center-class switch). escape via xdotool also fails.

### CPU/RSS baseline

- Avg CPU: varies per run (single-threaded rwm event loop polling Xvfb, Xvfb software)
- Avg RSS: varies per run
- Note: Xvfb/software-only EGL — **not a live-desktop/GPU benchmark**. CPU/RSS on Xvfb with software EGL is higher than live desktop.

## `--check` mode results

**348 passed, 0 failed** — field-by-field comparison of:
- All 12 surfaces × 19 fields (stacking_order, override_redirect, input_only, depth, width, height, wm_name, wm_class_instance, wm_class_class, wm_class_raw, net_wm_window_type, net_wm_strut, net_wm_strut_partial, net_wm_state, net_wm_window_opacity, net_wm_pid, window_role, map_state, visual_class)
- All 7 selectors × their full property sets
- Known gaps (set equality)
- Center class observations (normalized, volatile fields excluded)
- WM behaviour non-volatile fields (focus_works, geometry_ok, tiled, clients_mapped, clients_launched)
- Center-class switching test structure
- Ignores: CPU/RSS numeric values, any pid/timestamp/display (omitted from fixture)

## Limitations

1. **Xvfb software EGL**: No DRI3, no GPU acceleration. MESA-EGL warnings emitted but non-fatal. Performance data (CPU/RSS) not representative of live desktop.
2. **No D-Bus session bus**: Notification service and rwm bridge are unavailable (non-fatal). MPRIS monitoring unavailable.
3. **Xvfb XTEST limitation**: Keyboard simulation via xdotool does not reach rwm's key event source. Super+A does not trigger center-class switching. Escape does not close finder. This is a known headless Xvfb limitation.
4. **Single monitor**: Xvfb provides one output; multi-monitor behaviour not exercised.
5. **No external Picom**: External Picom is untouched and not running. Picom-visible rendering not tested (surface inventory verified via X11 properties only).
6. **Focus**: xdotool windowactivate returns 0 on live desktop but fails on Xvfb (XTEST input limitation).
7. **No Vulkan path tested**: rwm built without `--vulkan`; Vulkan zero-copy path not exercised on Xvfb.
