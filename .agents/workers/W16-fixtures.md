# W16: X11 Compatibility Fixtures + Baseline Evidence

**Owner:** W16 (worker from previous session)
**Branch:** `refactor/phase3-fixtures` (worktree: `/home/hi/Projects/rwm-p3-fixtures`)
**Report:** `.agents/workers/W16-fixtures.md` (in worktree)

## Summary

W16 created the X11 compatibility fixtures script (`scripts/x11_fixtures.py`) with `--capture` and `--check` modes. It captures all rwm-owned X11 windows and their properties, verifies known selector mappings, and provides field-by-field drift detection (348 checks).

## Status

- **Fixture script**: ✅ Working, `--check` mode: 348 passed, 0 failed
- **Fixture data**: `tests/fixtures/x11/surfaces.json` — 12 rwm windows, normalized (volatile fields omitted)
- **Baseline change**: `src/wm.rs` — clipboard.prepare() made non-fatal (mirrors existing clock/notify pattern, required for Xvfb EGL compatibility)
- **Test suite**: 260 passed, 0 failed, 1 ignored (matches baseline)
- **Known gaps documented**: dock trigger WM_NAME-only, no EWMH atoms, Xvfb XTEST limitation

## Compliance

- ✅ No modifications to live X11 session
- ✅ All runs use isolated Xvfb displays
- ✅ Non-destructive approach
- ✅ 7/7 known selectors verified against committed baseline
