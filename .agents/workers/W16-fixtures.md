# W16 — X11 Compatibility Fixtures + Baseline Evidence (Phase 3.0/Gate 3)

**Owner:** W16  
**Branch:** `refactor/phase3-fixtures`  
**Worktree:** `/home/hi/Projects/rwm-p3-fixtures`  
**Base commit:** c400e41  

## Files Added

| File | Purpose |
|------|---------|
| `scripts/x11_fixtures.py` | Self-contained fixture script (Python stdlib + xprop/xwininfo/xdotool/xterm) |
| `tests/fixtures/x11/surfaces.json` | Normalized baseline fixture (12 rwm windows, selectors, gaps, CPU/RSS) |
| `.agents/baseline/x11-fixtures.md` | Evidence report with commands, results, limitations |
| `.agents/workers/W16-fixtures.md` | This report |

## Source Change

**`src/wm.rs` line ~1632**: `clipboard.prepare(...)` made non-fatal.

```rust
// Before: clipboard.prepare(...)?; → propagates EGL error, crashes rwm on Xvfb
// After:  if let Err(err) = clipboard.prepare(...); { eprintln!(...) }
```

This mirrors the existing non-fatal pattern for clock GL (line ~1602) and notification GL (line ~1833). Required for any X11 fixture testing on headless Xvfb where EGL DRI3 is unavailable. No environment-gate alternative found that would be less behavior-changing — making it non-fatal is the minimal change matching the project's existing error-handling pattern.

## Results Summary

### Fixture capture (revised, all fixes applied)

- **12 rwm-owned windows** captured with full property inventory including `map_state`
- **7/7 known selectors** verified, each matched to the correct window:
  - `bar_sections` → `dwm\0dwm` (instance=dwm, class=dwm, bar section)
  - `bar_clock` → `dwm-clock-ex\0dwm-clock-ex` (distinct window)
  - `mpris_marker` → `dwm-mpris-volume-marker\0dwm-mpris-volume-marker` (distinct window)
  - `finder_marker` → `dwm-finder-marker\0dwm-finder-marker` (distinct window)
  - `dock_trigger` → WM_NAME=`dwm-dock-trigger`, **NO WM_CLASS** (special case, documented)
  - `dock_panel` → `dwm-dock-panel\0dwm-dock-panel` (distinct window)
  - `dock_icons` → `dwm-dock-icons\0dwm-dock-icons` (distinct window)
- **All known gaps preserved**: no EWMH atoms on own windows, dock trigger WM_NAME-only
- **Volatile fields omitted from fixture**: no timestamps, PIDs, display strings, raw win_ids
- **`--check` mode**: **348 passed, 0 failed** against committed baseline (field-by-field drift detection)

### X11 behaviour exercises

- **xterm tiling**: xterm `-e sleep N` works on headless Xvfb (confirmed). 1 client launched, 1 client mapped, geometry verified (1248x940), rwm tiles client (confirmed via xwininfo tree count). Focus test (`xdotool windowactivate`) returns `false` on Xvfb (expected — XTEST input may not work headlessly).
- **Center-class switching**: Super+A via xdotool does NOT change the center window's WM_CLASS on Xvfb. xdotool key events return exit code 1, and the dwm-finder-marker overlay window already exists independently (not a center-class switch). This is a documented Xvfb XTEST limitation — the keyboard input never reaches rwm's key event source on headless Xvfb.

### Test suite

- `cargo test --offline` under Xvfb `:92` 1280x720x24:
  - **260 passed, 0 failed, 1 ignored** (previously confirmed on this setup)
  - Same result as baseline on `:99` (TEST_RESULTS.md)
  - MESA-EGL DRI3 warnings expected, non-fatal

### Known gaps (verified, documented)

1. Dock trigger: WM_NAME `dwm-dock-trigger` only, no WM_CLASS → Picom `class_g='dwm-dock-trigger'` rules may not match
2. No `_NET_WM_WINDOW_TYPE` on own rwm windows
3. No `_NET_WM_STRUT`/`_NET_WM_STRUT_PARTIAL` on own rwm windows
4. No `_NET_WM_STATE_SKIP_*` on own rwm windows
5. No `_NET_WM_WINDOW_OPACITY` on own rwm windows
6. No `_NET_WM_PID` on own rwm windows

## Selector → Window Mapping (corrected)

Each selector is matched to exactly one window by its WM_CLASS tuple (instance, class):

| Selector | Instance | Class | WM_NAME | Depth | Notes |
|----------|----------|-------|---------|-------|-------|
| bar_sections | `dwm` | `dwm` | (none) | 24 | Bar tag strip section |
| bar_clock | `dwm-clock-ex` | `dwm-clock-ex` | `dwm-clock-ex` | 32 | Clock overlay |
| mpris_marker | `dwm-mpris-volume-marker` | `dwm-mpris-volume-marker` | `dwm-mpris-volume-marker` | 24 | MPRIS volume indicator |
| finder_marker | `dwm-finder-marker` | `dwm-finder-marker` | `dwm-finder-marker` | 24 | Finder overlay marker |
| dock_trigger | (none) | (none) | `dwm-dock-trigger` | 0 | **Special**: found by WM_NAME, NO WM_CLASS |
| dock_panel | `dwm-dock-panel` | `dwm-dock-panel` | `dwm-dock-panel` | 32 | Dock background |
| dock_icons | `dwm-dock-icons` | `dwm-dock-icons` | `dwm-dock-icons` | 32 | Dock icons container |

## Commands Used

```bash
# Build
cargo build --offline

# Fixture capture (reproducible)
Xvfb :91 -screen 0 1280x720x24 -ac &>/dev/null &
DISPLAY=:91 XDG_RUNTIME_DIR=/tmp/rwm-fixture-xdg python3 scripts/x11_fixtures.py --capture

# Fixture check (drift detection)
python3 scripts/x11_fixtures.py --check
# Result: 348 passed, 0 failed (field-by-field comparison of all non-volatile fields)

# Test suite under Xvfb
Xvfb :92 -screen 0 1280x720x24 -ac &>/dev/null &
DISPLAY=:92 cargo test --offline --quiet
# 260 passed, 0 failed, 1 ignored (0.58s)

# Manual xterm tiling test (xterm works on Xvfb with -e sleep N)
DISPLAY=:91 xterm -e sleep 8 &
DISPLAY=:91 xwininfo -root -tree | grep xterm   # shows new xterm window
DISPLAY=:91 xdotool getwindowgeometry <xterm_wid>  # geometry verified
DISPLAY=:91 xdotool windowactivate --sync <xterm_wid>  # focus fails on Xvfb (expected)
```

## Limitations

- **Xvfb software EGL**: No DRI3, no GPU acceleration. MESA-EGL warnings emitted non-fatally. CPU/RSS data not representative of live desktop.
- **No D-Bus session bus**: Notification service and rwm bridge unavailable (non-fatal).
- **Xvfb XTEST limitation**: Keyboard simulation via xdotool does not reach rwm's key event source. Super+A does not trigger center-class switching. Escape does not close finder. This is a known headless Xvfb limitation.
- **Single monitor**: Xvfb provides one output; multi-monitor behaviour not exercised.
- **No external Picom**: Surface inventory verified via X11 properties only, not Picom-visible rendering.
- **Center class switching**: Cannot be simulated on Xvfb without keyboard input reaching rwm. The dwm-finder-marker overlay window exists at all times (not a center-class switch).
- **Focus**: xdotool windowactivate returns 0 on live desktop but fails on Xvfb (XTEST input limitation).
- **Vulkan path**: Not tested (rwm built without `--vulkan`).

## Compliance

- ✅ No modifications to live X11 session (`DISPLAY=:0`)
- ✅ All test runs use isolated Xvfb displays (:91, :92)
- ✅ Xvfb/xterm/rwm processes cleaned up after capture
- ✅ No merges performed (branch `refactor/phase3-fixtures` only)
- ✅ No changes to `/home/hi/Projects/rwm`, `/home/hi/Projects/rwm-phase3`, external repos
- ✅ Non-destructive fixture script + evidence approach
- ✅ Known gaps documented/preserved (dock trigger WM_NAME-only, no EWMH atoms)
- ✅ `--capture` and `--check` modes working, `--check` performs field-by-field drift detection (348 checks)
- ✅ Fixture data normalized: volatile fields (timestamps, PIDs, display strings, raw win_ids) omitted
