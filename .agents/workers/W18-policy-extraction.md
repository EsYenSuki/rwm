# Worker W18 — Policy Extraction (Phase 3)

**Worker:** W18 (Non-OpenAI orchestrator)
**Branch:** `refactor/phase3-policy`
**Worktree:** `/home/hi/Projects/rwm-review`
**Status:** ACTIVE — integration in progress

## Objective

Extract genuinely platform-independent window management policy from `src/wm.rs` (14,331-line monolith) into `src/core/policy.rs`.

## Tasks Completed

### Task 1: Extract policy module (commit `58455bf`)

| Task | Status |
|------|--------|
| Define 8 pure policy functions in `src/core/policy.rs` | ✅ Done |
| Move `WinType` enum to policy module | ✅ Done |
| Re-export `WinType` from `core/mod.rs` | ✅ Done |
| Write 35 parity tests (34 + 1 follow-up) | ✅ Done |
| Wire `client_border()` in wm.rs → policy delegate | ✅ Done |

### Task 2: Integration — wire wm.rs call sites (commit `310b26b`)

| Task | Status |
|------|--------|
| Wire `effective_gaps_for()` in wm.rs → policy | ✅ Done |
| Wire `is_visible()` in wm.rs → policy | ✅ Done |
| Wire `wants_floating()` in wm.rs → policy | ✅ Done |
| Remove dead code (`smart_gaps_active` placeholder) | ✅ Done |
| Add `tiled_count == 0` parity test | ✅ Done |

## Test Evidence

| Build/Test | Result |
|------------|--------|
| Debug test | 359 passed, 0 failed, 1 ignored |
| Release build | Compiles successfully |
| Policy tests only | 35 passed, 0 failed |

## Functions Extracted (with integration status)

| Function | Module | wm.rs integration |
|----------|--------|-------------------|
| `wants_floating_policy` | policy.rs | ✅ wm.rs calls policy function |
| `has_fixed_size` | policy.rs | ✅ wm.rs calls policy function |
| `effective_gaps_for` | policy.rs | ✅ wm.rs delegates to policy |
| `is_visible` | policy.rs | ✅ wm.rs delegates to policy |
| `map_allowed` | policy.rs | ⏳ wm.rs local unchanged (calls policy) |
| `client_border` | policy.rs | ✅ wm.rs delegates to policy |
| `requests_fullscreen_size` | policy.rs | ⏳ wm.rs local unchanged (calls policy) |
| `should_apply_float_policy` | policy.rs | ⏳ wm.rs local unchanged (calls policy) |
| `should_keep_selection` | policy.rs | ⏳ wm.rs local unchanged (calls policy) |

## Follow-up Tasks

1. **Wire remaining policy functions in wm.rs:** `map_allowed`, `requests_fullscreen_size`, `should_apply_float_policy`, `should_keep_selection` — each still has a local wrapper that calls the policy version. Replace the local implementation with a direct delegation.
2. **`ensure_sel` extraction:** Selection inheritance/fallback at line ~4582 in wm.rs — can be extracted to a `selection_policy()` function.
3. **`fullscreen_windows` extraction:** Currently a filter-only method — simple to extract to a pure function that takes a list of clients and returns visible fullscreen indices.
4. **Config bridge:** Create a clean bridge from `config::SMARTGAPS` / `config::GAPPOH` etc. to policy parameters, avoiding passing raw config values through every call site.

## Known Limitations

- Policy uses `u64` for opaque window IDs (not `u32` from x11rb) — intentional for platform independence
- No Wayland implementation yet — policy functions are platform-agnostic but not yet used by a Wayland backend

## Model Usage

- Deep static analysis of 14,331-line wm.rs to identify policy boundaries
- Generated parity tests matching existing wm.rs behavior
- Progressive integration of policy delegation into call sites

## Commits

- `58455bf` core: extract platform-independent policy decisions from wm.rs
- `310b26b` wm: wire effective_gaps_for, is_visible, wants_floating to policy module
