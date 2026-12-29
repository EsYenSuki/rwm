# Phase 4: Smithay/Native Wayland Compositor Plan

## Objective
Implement native Wayland compositor using Smithay 0.7.x with calloop, replacing the X11 adapter with a dual-mode architecture that supports both X11 and Wayland backends from the same shared core/state/UI/commands.

## Contracts (from PHASE2_PLAN.md, CONTRACTS.md)

### Core Requirements
- One Rust repository, one application, shared core + platform adapters
- Smithay 0.7.x with calloop for native Wayland compositor
- GLES as initial renderer (renderer-neutral command boundary for later Vulkan)
- Preserve existing X11 paths; do not force through new GPU implementation
- Both backends feed same shared event/action interfaces

### Wayland Contract (Gate 4)
- xdg-shell, outputs, seats/XKB, selection/primary/DND, layer-shell
- XWayland support
- Native DRM/KMS per-output compositor
- Atomic test/submit, primary/overlay plane eligibility
- Hardware cursor + software fallback
- DMA-BUF, explicit sync, async/tearing with safe fallback
- Damage/buffer-age, frame callbacks/presentation feedback
- Nonblocking configure/commit
- Hotplug/VT/session recovery

### Non-negotiable Sequence
- Phase 3 must be completely verified before Phase 4 starts ✓
- No implementation of native Wayland precedes Phase 3 gate ✓
- Never merge main; use dedicated branches/worktrees ✓

## Phase 4 Structure

### 4.0: Smithay baseline + session management
- Add Smithay 0.7.x + calloop to Cargo.toml
- Create `src/platform/wayland/` module tree
- Implement session management (logind/D-Bus)
- Implement DRM device selection and Vulkan/OpenGL compatibility

### 4.1: Output management + XDG-Shell
- Implement output management (physical + logical)
- Implement XDG-Shell surface handling
- Implement configure/commit lifecycle
- Test: headless Xvfb with wayland compositor test client

### 4.2: Input handling (seats, XKB, pointer, keyboard, touch)
- Implement seat with XKB keyboard handling
- Implement pointer, keyboard, touch protocols
- Implement selection (wl_data_device), primary selection, DND
- Test: input event routing through shared actions

### 4.3: Damage/buffer-age + frame callbacks
- Per-output damage tracking via render::damage
- Buffer age tracking and damage diffing
- Frame callbacks and presentation feedback
- Gate 4 test: independently damage two outputs with differing client sizes, verify no cross-output damage bleed

### 4.4: XWayland
- XWayland integration via Smithay's xwayland integration
- Preserve X11 compatibility (selectors, quirks)
- Test: XWayland clients run alongside native Wayland clients

### 4.5: DRM/KMS + atomic commits
- DRM/KMS device enumeration and selection
- Atomic test/submit plane operations
- Primary/overlay plane eligibility
- Hardware cursor + software fallback
- DMA-BUF buffer import

### 4.6: Layer-shell + decoration protocols
- Layer-shell implementation
- Decorations protocol (server-side or client-requested)
- Test: layer-shell clients (dock, top panels, bottom panels)

## Implementation Approach

1. **Worktree-based**: Create separate worktree for Phase 4 (`refactor/phase4-wayland`)
2. **Incremental commits**: Each subphase commits to its own branch
3. **Testing**: Headless tests first, real hardware tests last
4. **Code reuse**: Shared core/state/UI/commands from Phase 3; only platform adapters are new

## Dependencies

- Smithay 0.7.x (offline cache required)
- calloop (event loop)
- logind/D-Bus for session management
- libdrm/libgbm/libEGL/libGLESv2
- Mesa GL/Vulkan drivers

## Risks

1. **Smithay offline availability**: Must verify Smithay crates are cached locally
2. **DRM/KMS requires physical GPU**: Testing may be limited in headless environments
3. **XWayland complexity**: Requires both X11 server and Wayland compositor running
4. **GLES compatibility**: Must work on systems with only GLES (no full GL)

## Timeline (estimated)
- 4.0: 1-2 workers
- 4.1: 2 workers
- 4.2: 2 workers
- 4.3: 1 worker (shared with Gate 4)
- 4.4: 1 worker
- 4.5: 1 worker
- 4.6: 1 worker
- Total: ~8-9 workers, ~2-3 weeks

## Gate 4 Criteria

1. XDG-Shell clients can be created, managed, and closed
2. Outputs are correctly reported (EDID + logical + physical dimensions)
3. Input routing works (keyboard, pointer, touch)
4. Selection/primary/DND functional
5. Damage tracking: no cross-output damage bleed with independent damage
6. Frame callbacks/presentation feedback working
7. XWayland clients run alongside native Wayland
8. DRM/KMS atomic commits working (on hardware)
9. All existing shared core/state/UI/commands contract tests pass
10. Independent review: no X11 type leaks into shared code

## Status (refactor/phase4-wayland)

- 4.0: done (Smithay/calloop baseline, feature gate).
- 4.1: done. Listening socket, retained calloop loop, CLI `--backend`, real-client lifecycle test, shared `core::workspace`.
- 4.2 (xdg-shell lifecycle, as scoped in the review brief; input is still open): done for null-buffer map state, transient toplevels excluded from tiling, popup placement/reposition/dismissal, and a two-connection scenario over the real socket. The shared focus-fallback decision `core::policy::choose_focus` is used by X11 `ensure_sel` and by the Wayland workspace. Serial semantics were checked against Smithay 0.7.1 source: an ack of any still-pending serial is accepted (older outstanding serials are dropped only once a newer one is acked), and an unknown or duplicate serial is a per-client protocol error. Tests in `src/platform/wayland/tests.rs` cover a delayed older ack followed by a newer serial, unknown and duplicate acks disconnecting only the offending client, a stalled peer that neither blocks others nor outlives the server, and null-buffer unmap followed by a fresh configure on remap. Not done: split of adoption focus from tree membership in `core::workspace`, popup grab coordinated with the seat, popup constraint/reposition tests beyond the existing two-client scenario, seat keyboard/pointer/XKB, selection/DND.
- 4.3 (seat input routed through shared `core::actions`): not started.
- Output: one fixed 1920x1080 virtual output. No EDID or output discovery until the hardware phase.
- Verification at the commit that adds this status: debug and release, default and `--features wayland`, offline and `--locked`. See D-014.

## Popup grab keyboard-focus fixes (fix/wayland-grab-focus branch)

- Deferred keyboard focus delivery: keyboard focus is NOT transferred to the popup until its first committed buffer arrives (fixes the race where the popup was unmapped and focus became stale).
- `restore_keyboard_focus` now checks that the saved surface is still alive AND has a buffer before restoring; if not, it recomputes the best eligible focused workspace target.
- `dismiss_grab()` helper: idempotent dismissal that sends `popup_done` exactly once.
- `toggle_fullscreen` and `run_action(FocusStack)` both call `dismiss_grab()` before reconfiguring workspace state, preventing keyboard focus leaks to the popup.
- 4 new wire tests added to `tests/popup_wire.rs` (16 total in the file now):
  - `deferred_keyboard_focus_delivered_on_map` — validates focus is deferred until map
  - `deferred_focus_dismiss_restores_parent_focus` — validates restore on outside press
  - `focus_stack_dismisses_popup_grab` — validates Alt+Tab dismisses grab
  - `restore_recomputes_when_saved_unmapped` — validates recomputation fallback

Note: The commit message claiming "491 passed 3x" was incorrect — the only repeated runs were filtered 30-test suites, not the full suite.

## Popup grab keyboard-focus fixes (fix/wayland-grab-focus branch)

- Deferred keyboard focus delivery: keyboard focus is NOT transferred to the popup until its first committed buffer arrives (fixes the race where the popup was unmapped and focus became stale).
- `restore_keyboard_focus` now checks that the saved surface is still alive AND has a buffer before restoring; if not, it recomputes the best focused workspace target.
- `dismiss_grab()` helper: idempotent dismissal that sends `popup_done` exactly once.
- `toggle_fullscreen` and `run_action(FocusStack)` both call `dismiss_grab()` before reconfiguring workspace state, preventing keyboard focus leaks to the popup.
- 4 new wire tests added to `tests/popup_wire.rs` (16 total in the file now):
  - `focus_stack_dismisses_popup_grab` — validates Alt+Tab dismisses grab
  - `restore_recomputes_when_saved_unmapped` — validates recomputation fallback

Note: The commit message claiming "491 passed 3x" was incorrect — the only repeated runs were filtered 30-test suites, not the full suite.
