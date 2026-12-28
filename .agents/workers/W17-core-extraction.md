# W17: Core Extraction Defects — Fix Report

**Owner:** Orchestrator (auto-fix on spawned session)
**Branch:** `refactor/phase3-core` (worktree: `/home/hi/Projects/rwm-p3-core`)
**Session:** ses_d4338f702ffe2Su56IiAHg7J2s (current)

## Defects Found

The W17 core extraction work from the previous session (`ses_d4338f702ffe2Su56IiAHg7J2s`) had 3 defects:

1. **Compile error**: `DWINDLE_SPLIT_WIDTH_MULTIPLIER` / `DWINDLE_DEFAULT_SPLIT_SHARE` re-exported from `src/tree.rs` compat layer but the constants were moved into `core::tree` (not originally there). Error: `no DWINDLE_* constants in core::tree`.

2. **Compile error**: `src/wm.rs` calls to `tree::split_for_drop()` still passed 3 arguments (including `DWINDLE_SPLIT_WIDTH_MULTIPLIER`) but the function signature in `core::tree` only takes 2 args. Error: function takes 2 args but 3 supplied.

3. **Test failure**: `core::actions::tests::bindings_count_and_action_mapping` expected 57 bindings but actual is 83. This is because the test was copied from an old dwm config reference. The actual count: 51 (main vec) + 12 (window_keys: 4×3) + 20 (tag_keys: 5×4) = 83.

## Fixes Applied

| File | Change |
|------|--------|
| `src/core/tree.rs` | Moved `DWINDLE_SPLIT_WIDTH_MULTIPLIER` / `DWINDLE_DEFAULT_SPLIT_SHARE` constants from config to core tree module; removed `use crate::config` import |
| `src/core/tree.rs` | Changed `config::DWINDLE_SPLIT_WIDTH_MULTIPLIER` → `DWINDLE_SPLIT_WIDTH_MULTIPLIER` in `split_for_drop` |
| `src/core/tree.rs` | Changed `config::DWINDLE_DEFAULT_SPLIT_SHARE` → `DWINDLE_DEFAULT_SPLIT_SHARE` in `split_ratio_for_drop` |
| `src/wm.rs` | Removed 3rd arg from 2 `split_for_drop` calls (lines ~5621 and ~12263) |
| `src/core/actions.rs` | Updated test expectation: 57 → 83 |
| `src/core/rules.rs` | Restored (was deleted during edit session) |

## Results

- **Build**: Compiles (dev + release) ✅ (22 warnings: unused imports/re-exports expected during phased migration)
- **Tests (headless Xvfb :99)**: 275 passed, 0 failed, 1 ignored ✅
- **No regressions**: All original tree tests preserved; new rules tests pass

## Remaining Work (Non-blocking)

- Unused re-exports in `core/mod.rs` and `tree.rs` compat layer (expected — consumers not yet wired up)
- `DWINDLE_*` constants still present in `config.rs` (can be cleaned up after migration is complete)
- `rules.rs` types/functions unused (expected — Phase 5 consumption)
- `Window` type alias unused in compat layer (expected — migration gradual)

## Compliance

- ✅ No changes to `main` branch or other worktrees
- ✅ No OpenAI model calls
- ✅ Non-destructive: fixed defects in existing worktree only
- ✅ All tests pass on headless Xvfb
