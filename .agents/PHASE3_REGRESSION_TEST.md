# Phase 3 Regression Test Evidence

## Phase 3.4 — X11 Regression Validation

### Test Date
2026-12-28

### Build Environment
- Platform: Linux (Ubuntu)
- Xvfb: `Xvfb :99 -screen 0 1280x720x24 -ac`
- Build: `cargo build --offline --release` = 42.24s (9 warnings)
- Release build: Clean, same 9 warnings as debug

### Test Results

| Metric | Value |
|--------|-------|
| Total tests | 314 |
| Passed | 313 |
| Failed | 0 |
| Ignored | 1 (GL/Vk test requiring real display) |
| Test time | 0.54s |

### Module Distribution

| Module | Count | Notes |
|--------|-------|-------|
| wm::tests | 193 | Window manager core behavior |
| tree | 28 | Layout tree operations |
| bar | 15 | Bar layout/computation |
| status | 12 | Battery/status bar |
| rules | 11 | Picom rule matching |
| mpris | 10 | MPRIS media control |
| tests_kernels | 8 | SIMD test kernels |
| geometry | 7 | Core geometry |
| osd | 4 | On-screen display |
| effects | 4 | Effect descriptions |
| damage | 4 | Damage tracking |
| bindings_parity | 4 | Keysym/bindings parity |
| sound | 3 | Audio service |
| actions | 3 | Core actions |
| keysym_parity | 2 | Keysym value verification |
| commands | 2 | Render commands |
| text | 1 | Text measurement |
| shape | 1 | Rounded rectangle coverage |

### Evidence of Correctness

1. **Duplicate function elimination**: Battery pixels and OSD icon raster functions moved from drw.rs to shared ui/status.rs and ui/osd.rs. Tests still pass with identical behavior.

2. **Core rules integration**: `src/core/rules.rs` now compiled as part of core module tree with 11 tests passing.

3. **Unified draw_bar pipeline**: New `draw_bar()` function in ui/bar.rs provides single entry point for bar layout/commands.

4. **Rect deduplication**: Duplicate Rect in finder_net.rs removed, now uses core::geometry::Rect.

5. **Test count increased**: 296 → 313 (+17 new tests from shared modules, rules module, and raster functions).

### Unsupported Tests
- Real X11 desktop testing (requires physical monitor output)
- Picom overlay validation (requires running Picom alongside rwm)
- GPU acceleration testing under real display (MESA-EGL warnings in Xvfb)

### Commands
```bash
# Build comparison
time cargo build --offline --release  # 42.24s

# Test suite under Xvfb
DISPLAY=:99 cargo test --offline --quiet  # 0.54s, 313 pass/0 fail/1 ignore

# Test count by module
cargo test --offline 2>&1 | grep "^test " | sed 's/test //' | cut -d'(' -f1 | sed 's/[^:]*:://;s/::.*//' | sort | uniq -c | sort -rn
```

### Warnings (9 total - all expected during phased migration)
- Unused re-exports (Edge, Gaps, Rect, etc.) — will be cleaned in Phase 4
- Unused Window type alias — removed in Phase 4
- Unused MOD_1, MOD_CONTROL imports — will be cleaned
- Unused x11::keysym::* import — will be cleaned

### Ignored Test
- 1 test ignored (GL/Vk test requiring real display, not Xvfb)
