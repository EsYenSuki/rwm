# G3 Workarea Fix — RandR Monitor Rect Clamping

## Bug
Xvfb RandR reports monitor mode 1280x1024, but X server screen is 1280x720.
Monitor rects were used directly without clamping to screen geometry.

## Impact
- `_NET_WORKAREA` was [0, 38, 1280, 986] → bottom=1024 > screen_h=720
- Workarea overflowed the visible screen area
- Picom could read invalid workarea and render incorrectly

## Fix
Compute intersection of each RandR monitor rect with screen geometry:
```rust
let rx = mx.max(sx);
let ry = my.max(sy);
let re = (mx + mw).min(sx + sw);
let be = (my + mh).min(sy + sh);
Rect { x: rx, y: ry, w: (re-rx).max(0), h: (be-ry).max(0) }
```

## Before/After
| Property | Before | After |
|----------|--------|-------|
| _NET_WORKAREA | [0, 38, 1280, 986] | [0, 38, 1280, 682] |
| Bottom edge | 1024 (invalid) | 720 (valid) |
| Right edge | 1280 (valid) | 1280 (valid) |

## Validation (2026-12-28)
- Isolated Xvfb :101 (1280x720x24)
- rwm launches, workarea valid, 14 windows created
- Screenshot via C XGetImage (P6, 24-bit RGB, 715 non-black in bar region)
- XTest 6/6 PASS
- SIGUSR1 lifecycle: default terminate, exit 138 (expected, not a bug)

## Files
- `src/main.rs` — monitor_rects() fix
- `src/wm.rs` — query_monitor_rects() fix
- `/tmp/g3_harness.sh` — executable regression harness
- `/tmp/g3_harness_v3.log` — full validation log
- `/tmp/xtest_results_v2.md` — XTest results
