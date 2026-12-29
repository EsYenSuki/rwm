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

**Astra's visual spec**: Stored in `wiki/rwm/mpris-panel-visual-spec.md` with all expected layout properties, z-order, and known regression descriptions. Outer rounded corners come from Picom (not RWM).

### New Regression Test: `mpris_panel_scroll_offset_is_live_not_hardcoded_42`
- Tests **two distinct non-42 offsets**: 17 and 23
- Verifies both flow through to `Command::ScrollText` unchanged
- Verifies FG color is **invariant** to scroll offset
- Verifies control GlyphRun positions are **fixed** at bh+4=39
- Verifies artwork command presence is **invariant** to scroll offset

## Build & Test Results

| Build | Path | SHA256 |
|---|---|---|
| Original (4a436bd) | `/tmp/rwm-original-4a436bd/target/release/rwm` | `f47026809abd91ead2e42c4945e7f1ca4b6ed502c42922d9ba0a4ee608f36609` |
| Fixed release (v5) | `/home/hi/Projects/rwm-fix-vulkan/target/release/rwm` | `6e2c3648add1567244761752840f534028c47c13897fb5ba2c19624fd0ce1ff4` |
| Fixed release (v6) | `/home/hi/Projects/rwm-fix-vulkan/target/release/rwm` | `4554afbefc419daf2aa7573aceb9f6f0c4b4e02dc09e6261e02455bf023a518b` |
| Fixed release (v7) | `/home/hi/Projects/rwm-fix-vulkan/target/release/rwm` | `4554afbefc419daf2aa7573aceb9f6f0c4b4e02dc09e6261e02455bf023a518b` |
| Fixed release (v8) | `/home/hi/Projects/rwm-fix-vulkan/target/release/rwm` | `91e999c7ade6f0d791266e66df35ef4b23aa8a5139c7b7cbbfd349c6a0a60f3c` |
| Debug stripped (v8) | `/home/hi/Projects/rwm-fix-vulkan/releases/rwm-debug-stripped` | `4ce6cd29c1a42c562725df2025afbda9d8961796128a309fd51f841c52c401fe` |

- **Source tests**: 390 passed, 0 failed, 1 ignored (+2 new regression tests vs v7)
- **WM_CLASS tests**: 15 passed, 0 failed
- **5 ENOSPC failures** in finder tests (disk full, not code regression)

## Code Diff Summary (v7 vs v6)

| File | Changes |
|---|---|
| `src/ui/bar.rs` | +73/-3: added `scroll: u32` param, removed hardcoded `42`, 1 new regression test, 8 existing tests updated |
| `src/wm.rs` | +1: production call site passes `scroll` |
| `releases/` | Updated debug-stripped binary |

## All 5 Symptoms Status

| # | Symptom | Status | Fix Commit |
|---|---------|--------|------------|
| 1 | Popup flickering (visualizer re-entry) | **FIXED** | f7f685f |
| 2 | Center geometry cache cleared every tick | **FIXED** | f7f685f |
| 3 | White scroll text | **FIXED** | f7f685f |
| 4 | Missing volume fill/knob | **FIXED** | f7f685f |
| 5 | Wrong Unicode glyphs | **FIXED** | f7f685f |

**Artwork rendering**: **FIXED** in ba5b58f (Artwork command variant + X11 adapter handler)
**Scroll offset**: **FIXED** in defb7f5 (hardcoded 42 → live scroll parameter)
**Status run height**: **FIXED** in fac33d9 (sbh = bh - BORDERPX*2, not panel_h - BORDERPX*2)

## Pending: Visual Verification by Luna then Astra
1. MPRIS cover art rendering with gradient overlay (ba5b58f)
2. Expanded panel: fixed-position content, no rwm-side scaling
3. All 5 original symptoms confirmed in live environment
4. Scroll text animation runs smoothly at live tick rate
5. Status run height correct (collapsed bh, not expanded panel_h)
