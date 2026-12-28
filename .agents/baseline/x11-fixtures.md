# X11 Compatibility Fixtures — Baseline Evidence

**Status:** Gate 3 baseline captured on 2026-12-28  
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

# Run cargo tests under Xvfb
Xvfb :92 -screen 0 1280x720x24 -ac &>/dev/null &
DISPLAY=:92 cargo test --offline --quiet
# Result: 260 passed, 0 failed, 1 ignored (0.58s)
```

## Fixture script

`scripts/x11_fixtures.py` — self-contained Python script (stdlib + subprocess) that:

1. **Builds rwm** if `target/debug/rwm` doesn't exist (runs `cargo build --offline`)
2. **Starts Xvfb** on `:91` with 1280x720x24x24
3. **Launches rwm** with isolated `XDG_RUNTIME_DIR`, unset `DBUS_SESSION_BUS_ADDRESS`
4. **Captures full surface inventory** via `xwininfo -root -tree` and per-window `xprop`/`xwininfo`:
   - All root children with `WM_NAME`, `WM_CLASS`, `_NET_WM_WINDOW_TYPE`, `_NET_WM_STRUT(_PARTIAL)`, `_NET_WM_STATE`, `_NET_WM_WINDOW_OPACITY`, `_NET_WM_PID`, geometry, map state, stacking order, override-redirect flag, input-only flag
5. **Verifies known selectors**: bar sections (`dwm`), clock (`dwm-clock-ex`), mpris marker (`dwm-mpris-volume-marker`), finder marker (`dwm-finder-marker`), dock trigger (`dwm-dock-trigger`), dock panel (`dwm-dock-panel`), dock icons (`dwm-dock-icons`)
6. **Checks center window classes** observed (dwm / finder / clipboard / notification / notification-history / state-notify)
7. **Exercises basic WM behaviour**: launches xterm windows (non-fatal on headless Xvfb), verifies focus/geometry via `xdotool`/`xwininfo`
8. **Captures CPU/RSS baseline** over 4 samples at 0.5s intervals
9. **Supports `--capture`** (write normalized fixture to `tests/fixtures/x11/surfaces.json`) and **`--check`** (compare against committed baseline, fail on drift)

## Source change

One non-destructive change to `src/wm.rs` (line ~1632):

```rust
// Before:  clipboard.prepare(...)?;  → crash on Xvfb (EGL_FALLBACK=0)
// After:   if let Err(err) = clipboard.prepare(...); { eprintln!(...) }
```

This makes the clipboard GL initialization non-fatal, mirroring how clock GL and notification GL are already handled. Required for any X11 fixture testing on headless Xvfb where EGL DRI3 is unavailable.

## Surface inventory results

### Windows captured: 12 rwm-owned

| # | WM_CLASS class | WM_CLASS name | WM_NAME | Depth | OR | InputOnly | Notes |
|---|----------------|---------------|---------|-------|-----|-----------|-------|
| 1 | dwm-dock-icons | dwm-dock-icons | dwm-dock-icons | 32 | ✓ | ✗ | Dock icon window |
| 2 | dwm-dock-panel | dwm-dock-panel | dwm-dock-panel | 32 | ✓ | ✗ | Dock background |
| 3 | dwm-finder-marker | dwm-finder-marker | dwm-finder-marker | 24 | ✓ | ✗ | Finder overlay marker |
| 4 | dwm-mpris-volume-marker | dwm-mpris-volume-marker | dwm-mpris-volume-marker | 24 | ✓ | ✗ | MPRIS volume marker |
| 5 | dwm | dwm | (none) | 24 | ✓ | ✗ | Bar tag strip |
| 6 | dwm-clock-ex | dwm-clock-ex | dwm-clock-ex | 32 | ✓ | ✗ | Clock overlay window |
| 7 | dwm | dwm | (none) | 32 | ✓ | ✗ | Bar center/title |
| 8 | dwm | dwm | (none) | 24 | ✓ | ✗ | Bar title section |
| 9 | dwm | dwm | (none) | 24 | ✓ | ✗ | Bar keyboard/status |
| 10 | dwm | dwm | (none) | 24 | ✓ | ✗ | Bar right section |
| 11 | dwm-dock-trigger | dwm-dock-trigger | dwm-dock-trigger | 0 | ✓ | ✓ | **InputOnly, NO WM_CLASS** |
| 12 | (tray window) | (none) | rwm | 0 | ✓ | ✗ | _NET_SYSTEM_TRAY_Sn host |

### Selector verification: 7/7 found

- ✅ `bar_sections`: `dwm\0dwm` — present, override-redirect, root visual (24-bit)
- ✅ `bar_clock`: `dwm-clock-ex\0dwm-clock-ex` — present, override-redirect, 32-bit ARGB
- ✅ `mpris_marker`: `dwm-mpris-volume-marker\0dwm-mpris-volume-marker` — present, override-redirect
- ✅ `finder_marker`: `dwm-finder-marker\0dwm-finder-marker` — present, override-redirect
- ✅ `dock_trigger`: `dwm-dock-trigger` — WM_NAME present, **no WM_CLASS** (expected mismatch)
- ✅ `dock_panel`: `dwm-dock-panel\0dwm-dock-panel` — present, override-redirect, 32-bit ARGB
- ✅ `dock_icons`: `dwm-dock-icons\0dwm-dock-icons` — present, override-redirect, 32-bit ARGB

### Known gaps (preserved)

1. Dock trigger: WM_NAME only, no WM_CLASS (known Picom mismatch — `class_g='dwm-dock-trigger'` rules may not match)
2. No `_NET_WM_WINDOW_TYPE` on own rwm windows
3. No `_NET_WM_STRUT` / `_NET_WM_STRUT_PARTIAL` on own rwm windows
4. No `_NET_WM_STATE_SKIP_TASKBAR` / `SKIP_PAGER` on own rwm windows
5. No `_NET_WM_WINDOW_OPACITY` on own rwm windows
6. No `_NET_WM_PID` on own rwm windows

### Center class observation

All 6 bar center windows observed with class `dwm\0dwm` (default state). Center class switching (finder/clipboard/notification/notification-history/state-notify/dwm) is triggered by user actions and would require interactive simulation (e.g., `xdotool` to send Super+A).

### WM behaviour

- xterm launch: 0 windows (xterm blocks on headless Xvfb waiting for pts allocation)
- Focus/geometry via xdotool: not tested (no xterm windows available)
- Note: xterm windows DO appear in `xwininfo -root -tree` when launched with `--display` on Xvfb, but the xterm process itself may hang waiting for pts allocation.

### CPU/RSS baseline

- Avg CPU: 102.0% (single-threaded rwm event loop polling Xvfb, Xvfb software)
- Avg RSS: ~126.7 MB
- Note: Xvfb/software-only EGL — **not a live-desktop/GPU benchmark**. CPU/RSS on Xvfb with software EGL is higher than live desktop.

## Test results

- `cargo test --offline --quiet` under Xvfb `:92` 1280x720x24: **260 passed, 0 failed, 1 ignored** (0.58s)
- MESA-EGL DRI3 warnings expected (no DRI3 on Xvfb), do not cause failures
- Same result as baseline on `:99` (verified in TEST_RESULTS.md)

## `--check` mode results

All 12 checks passed:
- Window count: 12 >= baseline 12
- All 7 selectors present in both captures
- Known gaps preserved
- Dock trigger WM_CLASS absence preserved
- Override-redirect preserved on all rwm windows
- `_NET_WM_WINDOW_TYPE` absent on own windows preserved

## Limitations

1. **Xvfb software EGL**: No DRI3, no GPU acceleration. MESA-EGL warnings emitted but non-fatal. Performance data (CPU/RSS) not representative of live desktop.
2. **No D-Bus session bus**: Notification service and rwm bridge are unavailable (non-fatal). MPRIS monitoring unavailable.
3. **No xterm pts**: xterm blocks waiting for pts on headless Xvfb. Basic WM tiling/focus exercises skip xterm-dependent checks.
4. **Single monitor**: Xvfb provides one output; multi-monitor behaviour not exercised.
5. **No Picom**: External Picom is untouched and not running. Picom-visible rendering not tested (surface inventory verified via X11 properties only).
6. **Center class switching**: Not simulated (requires user-action simulation via xdotool). Only default `dwm` class observed.
7. **No Vulkan path tested**: rwm built without `--vulkan`; Vulkan zero-copy path not exercised on Xvfb.
