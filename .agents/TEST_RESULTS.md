# Test Results

## Scope

- **Binary**: `rwm` (Wayland build)
- **Flags**: `--features wayland`
- **Filter**: all tests (no filter applied)

## Result

- **Passed**: 498
- **Failed**: 0
- **Ignored**: 1
- **Total**: 499

## Command

```sh
CARGO_TARGET_DIR=/home/hi/.cache/rwm-popup-test-build/target \
env -i PATH=/usr/bin:/bin CARGO_HOME=/home/hi/.cargo RUSTUP_HOME=/home/hi/.rustup \
  HOME=/tmp/rwm-popup-private TMPDIR=/tmp/rwm-popup-private \
  XDG_RUNTIME_DIR=/tmp/rwm-popup-private-private \
  CARGO_TARGET_DIR=/home/hi/.cache/rwm-popup-test-build/target \
  cargo test --offline --locked -j1 --features wayland --bin rwm -- --test-threads=1
```

## Popup wire tests

All 19 popup wire integration tests pass, covering:

- Serial-based popup grab acceptance/rejection
- Alt+Tab and FocusStack dismissing popup grabs
- Keyboard focus restoration on popup dismiss
- Popup dismiss on parent toplevel destruction
- Cross-client keyboard isolation
- Double `popup_done` prevention (parent destroy + grab dismiss overlap)
- Two-client keyboard focus transfer via Alt+Tab
