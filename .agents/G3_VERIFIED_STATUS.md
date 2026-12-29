# G3 Verified Status — Vulkan Regressions Fixed (2026-12-29 v5)

**Branch**: `fix/vulkan-regressions` @ `0db30c4` (based on 30a2929)
**Fixed hash**: `0db30c479a57a3f66a5c29d48b24d07e39667a91`
**G3 Status**: FIXED — pending visual verification on real hardware

## User-Reported Regressions (all 5)

### Symptom 1-2: Finder/Clipboard/Notification flickering (bar 38 -> expanded -> 38 repeatedly)
**Root Cause**: `draw_bars()` visualizer section placed the center window at visualizer dimensions even when a popup owned it, conflicting with `resize_bar_win()` which sets popup geometry. Every tick the popup geometry was overwritten by visualizer dimensions.
**Fix**: Added popup-active guards in `src/wm.rs` line ~8913 to skip center window placement in `draw_bars()` when finder/clipboard/notification owns the center window. `resize_bar_win()` exclusively handles popup geometry.

### Symptom 3: MPRIS scrolling title is white, lost original color
**Root Cause**: `ScrollText` command lacked an `fg` color field. The X11 adapter in `drw.rs` hardcoded `[1.0, 1.0, 1.0, 1.0]` (white) for all scroll text rendering. The original `paint_runs()` and `status_contents()` passed per-run foreground colors from status tokens.
**Fix**: Added `fg: Color` field to `Command::ScrollText` in `render/commands.rs`. Updated all 3 creation sites in `ui/bar.rs` to pass the correct foreground color from status token parsing. X11 adapter now uses `fg.to_rgba()`.

### Symptom 4: MPRIS expanded animation scales contents + missing fill bar and knob
**Root Cause (content)**: Volume fill bar (`0xa6e3a1`) and knob (`0xb8e9b4`) were never ported to the command pipeline — only the track background was drawn.
**Root Cause (centering)**: The expansion animation centering/scale effect is a compositor (Picom EGL bloom) issue — rwm draws content at fixed (0,0) origin, window simply resizes to `bh*2`.
**Fix**: Restored volume fill bar and knob `FillRect` commands in `mpris_panel_commands()` using `volume_position()` and `mpris_knob()` matching the original `paint_mpris`.

### Symptom 5: MPRIS previous/play/pause/next glyphs wrong
**Root Cause**: Unicode codepoints changed from FontAwesome to Nerd Font icons, AND the play/pause toggle was lost.
- Original: `f04c` (pause) / `f04b` (play) / `f04a` (prev) / `f04e` (next)
- Changed to: `e004` / `e004` / `e022` / `e026` (no toggle, wrong icons)
**Fix**: Reverted to original FontAwesome codepoints with proper play/pause toggle based on `player.playing`.

## Build Artifacts

| Build | Path | SHA256 |
|---|---|---|
| Original baseline (4a436bd) | `/tmp/rwm-original-4a436bd/target/release/rwm` | `f47026809abd91ead2e42c4945e7f1ca4b6ed502c42922d9ba0a4ee608f36609` |
| Fixed release (0db30c4) | `/home/hi/Projects/rwm-fix-vulkan/target/release/rwm` | `6e2c3648add1567244761752840f534028c47c13897fb5ba2c19624fd0ce1ff4` |

## Launch Instructions

### Fixed release:
```
exec /home/hi/Projects/rwm-fix-vulkan/target/release/rwm --vulkan
```

### Screenshot capture helper:
```
chmod +x /home/hi/Projects/rwm-fix-vulkan/capture-regions.sh
# Usage: ./capture-regions.sh <scene_name>
```

## Code Diff Summary
- `src/render/commands.rs`: +2 lines — added `fg: Color` to `ScrollText`
- `src/drw.rs`: ±2 lines — X11 adapter uses `fg.to_rgba()` instead of white
- `src/ui/bar.rs`: +19/-4 lines — ScrollText color propagation, FontAwesome glyphs, fill/knob
- `src/wm.rs`: +9/-1 lines — popup guards in `draw_bars()` MPRIS panel caller + visualizer skip

## Tests
- Source tests: 380/381 pass, 0 failed, 1 ignored (same as baseline)
- WM_CLASS tests: 15/15 pass
- No regressions introduced

## Pending Visual Verification
All five symptoms need confirmation on real hardware with:
1. Opening finder — no flicker, icons visible
2. Clipboard panel — no flicker
3. MPRIS scroll text color — not white
4. MPRIS expanded — fill bar and knob visible, centered by compositor (not rwm)
5. MPRIS controls — correct glyphs, play/pause toggle working
