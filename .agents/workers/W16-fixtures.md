# W16 — X11 Compatibility Fixtures + Baseline Evidence (Phase 3.0/Gate 3)

**Owner:** W16  
**Branch:** `refactor/phase3-fixtures`  
**Worktree:** `/home/hi/Projects/rwm-p3-fixtures`  
**Base commit:** c400e41

## Files Added

| File | Purpose |
|------|---------|
| `scripts/x11_fixtures.py` | Self-contained fixture script (Python stdlib + xprop/xwininfo/xdotool) |
| `tests/fixtures/x11/surfaces.json` | Normalized baseline fixture (12 rwm windows, selectors, gaps, CPU/RSS) |
| `.agents/baseline/x11-fixtures.md` | Evidence report with commands, results, limitations |
| `.agents/workers/W16-fixtures.md` | This report |

## One Source Change

**`src/wm.rs` line ~1632**: `clipboard.prepare(...)` made non-fatal.

```rust
// Before: clipboard.prepare(...)?; → propagates EGL error, crashes rwm on Xvfb
// After:  if let Err(err) = clipboard.prepare(...); { eprintln!(...) }
```

This mirrors the existing non-fatal pattern for clock GL (line ~1602) and notification GL (line ~1833). Required for any X11 fixture testing on headless Xvfb where EGL DRI3 is unavailable.

## Results Summary

### Fixture capture

- **12 rwm-owned windows** captured with full property inventory
- **7/7 known selectors** verified present
- **All known gaps preserved**: no EWMH atoms set on own windows, dock trigger WM_NAME-only preserved
- `--check` mode: **12 passed, 0 failed** against committed baseline (drift-free)

### Test suite

- `cargo test --offline --quiet` under Xvfb `:92` 1280x720x24:
  - **260 passed, 0 failed, 1 ignored** (0.58s)
  - Same result as baseline on `:99` (TEST_RESULTS.md)
  - MESA-EGL DRI3 warnings expected, non-fatal

### Known gaps documented (verified)

1. Dock trigger: WM_NAME `dwm-dock-trigger` only, no WM_CLASS → Picom `class_g='dwm-dock-trigger'` rules may not match
2. No `_NET_WM_WINDOW_TYPE` on own rwm windows
3. No `_NET_WM_STRUT`/`_NET_WM_STRUT_PARTIAL` on own rwm windows
4. No `_NET_WM_STATE_SKIP_*` on own rwm windows
5. No `_NET_WM_WINDOW_OPACITY` on own rwm windows
6. No `_NET_WM_PID` on own rwm windows

## Commands Used

```bash
# Build
cargo build --offline

# Fixture capture
Xvfb :91 -screen 0 1280x720x24 -ac &>/dev/null &
DISPLAY=:91 python3 scripts/x11_fixtures.py --capture

# Fixture check (drift detection)
python3 scripts/x11_fixtures.py --check

# Test suite under Xvfb
Xvfb :92 -screen 0 1280x720x24 -ac &>/dev/null &
DISPLAY=:92 cargo test --offline --quiet
# 260 passed, 0 failed, 1 ignored (0.58s)
```

## Limitations

- Xvfb software EGL (no DRI3, no GPU acceleration)
- No D-Bus session bus (notification service, bridge unavailable — non-fatal)
- No xterm pts (WM tiling exercises skip xterm-dependent checks)
- Single monitor output only
- No external Picom (surface inventory verified via X11 properties only)
- Center class switching not simulated (requires user-action via xdotool)
- Vulkan path not tested (rwm built without `--vulkan`)

## Compliance

- ✅ No modifications to live X11 session (`DISPLAY=:0`)
- ✅ All test runs use isolated Xvfb displays
- ✅ Xvfb/xterm/rwm processes cleaned up after capture
- ✅ No merges performed (branch `refactor/phase3-fixtures` only)
- ✅ No changes to `/home/hi/Projects/rwm`, `/home/hi/Projects/rwm-phase3`, external repos
- ✅ Non-destructive fixture script + evidence approach
- ✅ Known gaps documented/preserved (dock trigger WM_NAME-only, no EWMH atoms)
- ✅ `--capture` and `--check` modes working, `--check` passes
