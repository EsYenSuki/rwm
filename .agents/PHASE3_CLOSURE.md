# Phase 3 Closure — Owner Manual Acceptance (2026-12-29)

## Decision: G3 closed — user manual acceptance of fixed X11 release

**Owner**: User (RWM owner)
**Accepted ref**: `fix/x11-panel-parity@86f22a0fdf479e0e89f0f020ba3e2e3a9edf737e`
**Integrated into**: `refactor/phase3-remediation@ede5b7f`
**Decision date**: 2026-12-29

## Scope of accepted fixes

The following commits from `fix/x11-panel-parity` were cherry-picked into `refactor/phase3-remediation`:

| Commit | Fix Description |
|--------|----------------|
| `86f22a0` | MPRIS expanded panel cell backgrounds now match original 4a436bd |
| `59e418c` | Hide bar windows in fullscreen by skipping draw_bars for fullscreen monitors |
| `9d4078b` | MPRIS expanded panel playback button shows action (pause while playing) |
| `5a4519a` | MPRIS glyph codepoints and progress fill regression (v9) |
| `fac33d9` | MPRIS panel status run height uses collapsed-bar height (bh) not panel height |
| `defb7f5` | Replace hardcoded scroll=42 in mpris_panel_commands with live offset |
| `ba5b58f` | MPRIS artwork rendering + regression tests for coordinate system, glyphs, color |
| `f7f685f` | MPRIS scrolling color, glyphs, fill/knob + popup flickering |
| `30a2929` | G3: update status — clock regression fixed (cherry-picked 01fc34b) |

## Verification evidence (recorded, not fabricated)

### Build
- Debug build: clean (32 warnings, all expected phased-migration unused imports)
- Release build: clean (release profile optimized, 32 warnings)
- No compilation errors

### Test results
- Total: 407 pass, 0 fail, 1 ignored (GL/Vk display test)
- Test time: ~1.2s debug / ~0.57s release test binary
- All MPRIS tests pass: glyph codepoints, scroll offset, artwork rendering, playback toggle, cell backgrounds, fullscreen bar visibility, status height, volume colors

### Production source verification
- Source diff `86f22a0..ede5b7f` confirms production code in `src/ui/bar.rs`, `src/drw.rs`, `src/render/commands.rs`, `src/wm.rs` is functionally identical
- Only test-only doc comments differ (non-breaking additions from merge conflict resolution)
- No accidental changes to production code paths

## Limitations and remaining checks (deferred to Phase 6 / later gates)

**NOT verified, blocked by hardware/live session:**
- Live desktop visual regression (no pixel comparison claim)
- Picom EGL backend compatibility (backend unavailable on Xvfb)
- Real multi-monitor GPU output
- Performance comparison (CPU, memory, frame timing on real hardware)
- Keyboard/focus/client window behavior with live clients
- SIGUSR1 lifecycle handling (rwm exits on signal)
- Direct scanout plane eligibility (requires real GPU + DRM)

**Known preserved behaviors:**
- Dock-trigger WM_NAME-only selector mismatch documented/preserved
- Text metrics/window identities preserved via Xft
- XRender fallback path maintained
- All existing X11 properties, atoms, EWMH behaviors unchanged

## No retroactive fabrication

- No original-vs-fixed screenshots were captured (Xvfb GL error handling differs)
- No hardware performance measurements claimed
- No unmeasured GPU capability assertions
- No VM screenshots or live desktop captures in this record

## Superseded gates

This owner decision supersedes previous gate instruction in `.agents/` that G3 required independent Picom visual regression. The visual regression remains documented as hardware-blocked but the X11 functional integration is now accepted by the user as owner.

The remaining hardware-blocked items are recorded as Phase 6 follow-ups, not as blockers to Phase 4.
