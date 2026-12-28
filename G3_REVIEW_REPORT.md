# G3 Independent Review Report — Bar Integration Refactor

**Reviewer:** G3 (Independent OpenCode Reviewer)  
**Date:** 2026-12-28  
**Worktree:** `/home/hi/Projects/rwm-review`  
**Branch:** `refactor/phase2-planning`  
**Commit:** `18db863 docs: G3 independent review — G3 OPEN, Phase 4 premature`  
**Comparison baseline:** `main@4a436bd` (pre-refactor)

---

## Executive Summary

The bar integration refactor extracts bar layout/geometry math from `wm.rs` into a shared module at `src/ui/bar.rs` and introduces a backend-neutral command model at `src/render/commands.rs`. The **shared bar model functions** (`bar_widths`, `place_bar`, `tags_width`, `tags_commands`, `title_commands`, `kb_commands`, `clock_bar_commands`, `tag_at`, `mpris_transport_hit`) are structurally correct and match legacy behavior. However, the `draw_bar()` entry point — the intended single "measure → layout → emit commands" pipeline — is **never consumed by production code**. The X11 adapter's `draw_bars()` still makes 34 direct `self.drw.*` calls. The `status_commands` and `center_commands` placeholder stubs return empty vectors.

---

## Detailed Review

### C1: `draw_bar()` Pipeline Correctness — FAIL

| Sub-check | Result | Evidence |
|-----------|--------|----------|
| Function signature exists | ✅ PASS | `ui/bar.rs:574` — `draw_bar(m, &BarLayoutInput, occupied, selected, title, kb_text) -> (BarPlacement, Vec<Command>)` |
| Placement returned is correct | ✅ PASS | `place_bar(input)` computes all section rects identically to legacy `wm.rs::clock_gap`/`clock_place`/`clock_text_place` math |
| Commands returned are correct | ✅ PASS | Commands are emitted in layout order: tags → title → kb → status → clock → center |
| `draw_bar()` consumed in production | ❌ **FAIL** | `grep -rn "draw_bar(" src/wm.rs` = 0 matches. `draw_bars()` uses direct `self.drw.tags()`, `self.drw.title()`, `self.drw.kb()`, `self.drw.clock_bar()`, `self.drw.status()`, `self.drw.status_runs()`, `self.drw.mpris_panel()` |
| Legacy pipeline replaced | ❌ **FAIL** | `draw_bars()` at `wm.rs:8742` still calls `self.drw.resize()` / `self.drw.tags()` / `self.drw.map()` for each section individually |

**Detail:** The `draw_bar()` function at `ui/bar.rs:574` constructs placement via `place_bar(input)` and emits commands for tags, title, kb, status, clock, and center sections. The return type `(BarPlacement, Vec<Command>)` is well-designed. However, the function is dead code — no production caller invokes it. The existing `draw_bars()` in `wm.rs` continues to use the old `Drw` method calls directly. This is the same G3 gap identified by the prior independent review (R3: FAIL).

---

### C2: Section Command Generators — PASS (with caveats)

#### C2a: `tags_commands` — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| Border fill | ✅ PASS | First command: `FillRect { rect: Rect{0,0,w,bh}, color: Color::from_hex(CLRBORDER) }` — matches legacy `drw.tags` calling `rect` with CLRBORDER |
| Tag cells | ✅ PASS | Loop 0..TAG_COUNT draws `GlyphRun` at x-offset `tw` per tag, with `scheme_norm()` or `scheme_tag(i)` based on occupied bit |
| Selected underline | ✅ PASS | Drawn at `y = bh_n - ULINESTROKE` (i.e. `bh - BORDERPX*2 - ULINESTROKE`), matching dwm's underline position |
| Layout symbol | ✅ PASS | Drawn last at `x += tw` per tag, using `scheme_layout()` |
| Width formula | ✅ PASS | `tw = m.textw(TAG_LABEL)` used consistently, matching `tags_width()` function |
| Tests pass | ✅ PASS | `tags_commands_preserve_order_geometry_and_colors` (line 910) validates 8 commands, correct rects/colors |

#### C2b: `title_commands` — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| Border fill | ✅ PASS | `FillRect { rect: {0,0,w,bh}, color: Color::from_hex(CLRBORDER) }` |
| Icon path | ✅ PASS | Draws `Command::Image` at `x + CLIENT_ICON_LEFT_PAD`, y-centered, then advances x by `ICON_LEFT_PAD + icon.width + ICON_SPACING` |
| Icon path disables lpad | ✅ PASS | `title_lpad = 0` when icon present — matches legacy "drw_text's lrpad/2 would add another ~8px" comment and behavior |
| Launcher fallback | ✅ PASS | When `icon.is_none()`, draws `LAUNCHERS` glyphs with `scheme_layout()` at `lrpad/2` padding |
| Title name | ✅ PASS | Remaining width `w - x` drawn with `scheme_title()` and `title_lpad` padding |
| No title when it doesn't fit | ✅ PASS | `if tw > 0` guard before title name command |
| Icon geometry | ✅ PASS | Icon x at `BORDERPX + CLIENT_ICON_LEFT_PAD`, y at `(bh - icon.height) / 2` |
| Tests pass | ✅ PASS | `title_commands_match_legacy_launcher_and_name_geometry` (line 753) and `title_commands_place_icon_and_zero_title_padding` (line 820) |

#### C2c: `kb_commands` — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| Border fill | ✅ PASS | `FillRect { rect: {0,0,w,bh}, color: Color::from_hex(CLRBORDER) }` |
| Content background | ✅ PASS | `FillRect { rect: {0,BORDERPX,w,bh_n}, color: scheme.bg }` |
| Text placement | ✅ PASS | `GlyphRun` at `y = BORDERPX + VERTPADBAR/2`, `h = bh - VERTPADBAR`, `lpad = KBLAYOUTPAD`, with `scheme_title` colors |
| Height clamping | ✅ PASS | `rh = (bh - VERTPADBAR).max(0)` guard |
| Tests pass | ✅ PASS | `kb_commands_preserve_background_and_text_rect` (line 965) |

#### C2d: `clock_bar_commands` — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| Border fill | ✅ PASS | Full-width `FillRect` with `CLRBORDER` |
| Inner background | ✅ PASS | `FillRect` at `y=BORDERPX`, `h=bh_n` with `scheme_title().bg` |
| Height guards | ✅ PASS | `if bh_n > 0` guard; empty vec when `w<=0 || bh<=0`; 1 command (border only) when `bh <= BORDERPX*2` |
| Tests pass | ✅ PASS | `clock_bar_commands_preserve_border_and_fill` (line 883) |

#### C2e: `status_commands` — ❌ FAIL (Placeholder stub)

| Property | Result | Evidence |
|----------|--------|----------|
| Function exists | ✅ PASS | `ui/bar.rs:611` — `fn status_commands(m, status) -> Vec<Command>` |
| Returns correct commands | ❌ **FAIL** | Body is `// Phase 3 placeholder: status commands wired via X11 adapter.` followed by `Vec::new()` |
| Legacy equivalent | ✅ Known | Legacy uses `drw.status()` for custom strings and `drw.status_runs()` for typed runs, both of which paint rects, scroll text, battery gauges, etc. |

**Detail:** The `status_commands` function is a stub. Status rendering in `draw_bars()` still goes through the legacy `drw.status()` / `drw.status_runs()` path in `wm.rs:8869-8875`. The stub correctly identifies "Phase 3 placeholder" status but does not yet produce any commands.

#### C2f: `center_commands` — ❌ FAIL (Placeholder stub)

| Property | Result | Evidence |
|----------|--------|----------|
| Function exists | ✅ PASS | `ui/bar.rs:620` — `fn center_commands(m, &BarPlacement, &BarWidths) -> Vec<Command>` |
| Returns correct commands | ❌ **FAIL** | Body is `// Phase 3 placeholder: center overlay commands wired via X11 adapter.` followed by `Vec::new()` |
| Legacy equivalent | ✅ Known | Legacy uses `drw.clock_bar()`, `drw.clock_text()`, `drw.clock_text_overlay()`, `drw.osd()` — all called via `draw_clock()` at `wm.rs:6953` |

**Detail:** Same pattern — stubs in `ui/bar.rs` that will be filled in Phase 3. `draw_clock()` at `wm.rs:6953` still uses direct `Drw` methods.

---

### C3: `execute_commands` — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| `FillRect` handled | ✅ PASS | Calls `self.rect(rect.x, rect.y, rect.w as i32, rect.h as i32, color.to_rgba())` — direct mapping to legacy `drw::rect` |
| `Image` handled | ✅ PASS | Validates `opacity == 1.0` and `src.is_none()`, then looks up picture from `client_icon` cache by `id`, `w`, `h` — matches legacy `client_icon_picture` caching |
| `GlyphRun` handled | ✅ PASS | When `background.is_some()`, calls `self.text()` (with bg fill). When no bg, calls `self.text_transparent()` — matches legacy behavior exactly |
| `GlyphRun` lpad passed | ✅ PASS | `lpad` forwarded directly to `self.text()` / `self.text_transparent()` |
| Opacity rejected for non-1.0 | ✅ PASS | Returns `Err("X11 bar adapter does not support glyph opacity")` — safe failure |
| Unknown commands rejected | ✅ PASS | Wildcard `_` returns `Err("X11 bar adapter: unsupported render command")` |
| Metrics requirement | ✅ PASS | `GlyphRun` requires `Option<&Metrics>` — returns error if absent. `clock_bar()` correctly calls `execute_commands_inner(None, ...)` since it uses no text |
| Image resource validation | ✅ PASS | Filters `client_icon` by `cached.id == resource.0 && cached.w == dst.w && cached.h == dst.h`, then calls `self.pic()` |

---

### C4: Scroll State Threading — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| Scroll source in draw_bars | ✅ PASS | `let (scroll, progress, marker_hovered) = (self.mpris_scroll_px, self.mpris.current_progress(), self.mpris_marker_hovered)` at `wm.rs:8783` |
| Scroll passed to legacy drw methods | ✅ PASS | `drw.status(..., scroll, progress)` at line 8871; `drw.status_runs(..., scroll, progress)` at line 8874; `drw.mpris_panel(..., scroll, ...)` at line 8841 |
| Scroll in paint_runs | ✅ PASS | `drw.rs:1215` — `self.scroll_text(m, x, y, h, &run.text, fg, progress, scroll)` uses scroll for animated text wrapping |
| Scroll in status_contents | ✅ PASS | `drw.rs:1827` — same `scroll_text` call for `ScrollText` tokens |

**Detail:** Scroll state is correctly threaded through the X11 adapter path. The command model itself does not carry scroll state (it's a render-time animation parameter), which is appropriate since the command model only describes static geometry/atoms — the adapter handles animation internally.

---

### C5: Hit Tests — PASS

#### C5a: `tag_at` — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| BORDERPX offset | ✅ PASS | `x = x - BORDERPX` before index computation, matching legacy `Drw::tags` which draws tags starting at `BORDERPX` |
| Out-of-range returns None | ✅ PASS | `idx >= TAG_COUNT` check |
| Zero cell width returns None | ✅ PASS | `tag_cell_width <= 0` guard |
| Legacy match test | ✅ PASS | `tag_hit_matches_drw_tag_cells` (line 1001) verifies: `tag_at(0, 27)`=None, `tag_at(2, 27)`=tag0, `tag_at(28, 27)`=tag0, `tag_at(29, 27)`=tag1, etc. |

#### C5b: `mpris_transport_hit` — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| Control w=34 | ✅ PASS | First 34px = play/pause button |
| Slider region excluded | ✅ PASS | `slider_x = 46`, slider excluded from transport hits |
| Volume region | ✅ PASS | `volume_x = slider_x + slider_w + 6`, 46px wide = volume button |
| Previous button | ✅ PASS | `previous_x = volume_x + 46`, 34px wide |
| Next button | ✅ PASS | `next_x = previous_x + control_w`, 34px wide |
| Legacy match test | ✅ PASS | `mpris_transport_hit_regions` (line 1014) validates all regions |

---

### C6: Metrics/Widths — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| `tags_width` formula | ✅ PASS | `(0..TAG_COUNT).map(|_| m.textw(tag_label)).sum() + BORDERPX + m.textw(layout_symbol)` — matches dwm's `tagsbarwidth()` |
| `bar_widths` formula | ✅ PASS | Same `used = tw + rw + cw + kw + 4*BARGAP + tray + tray_gap` and `avail = bar_w - used`, `budget = avail - BORDERPX`, `tlw = BORDERPX + title_content.min(budget)` — identical to legacy |
| `status_width` via metrics | ✅ PASS | `barwidths()` at `wm.rs:3710-3714` computes status width via `metrics.status_width()` for custom and `metrics.status_runs_width()` for typed — matching legacy |
| `center_width` computation | ✅ PASS | `bm.rs:3718-3725` — same Finder/clipboard/notification/clock width logic as legacy `clock_gap` |
| `bar_widths` caps title | ✅ PASS | `if tlw > avail { tlw = avail }` — prevents overflow |
| `bar_widths` collapses | ✅ PASS | `if avail <= BORDERPX` → `tlw = 0` — no space = no title section |
| `mpris_expanded` minimum | ✅ PASS | `if mpris_expanded { rw = rw.max(320 + HORIZPADBAR) }` — 320px minimum for MPRIS panel |
| Tests pass | ✅ PASS | `bar_widths_matches_legacy_equations`, `bar_widths_caps_title_and_collapses_when_no_space`, `mpris_expanded_enforces_minimum_right_width` all pass |

---

### C7: Icon Caching — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| `CachedClientIcon` struct | ✅ PASS | `drw.rs:59-66` — `id`, `w`, `h`, `pixmap`, `picture` — same fields as legacy |
| `client_icon_picture` upload | ✅ PASS | `drw.rs:1933` — checks `cached.id == icon.id && cached.w == icon.width && cached.h == icon.height` before re-uploading |
| `execute_commands` validation | ✅ PASS | `drw.rs:1043-1048` — same cache key check in the Image command handler |
| Old picture cleanup | ✅ PASS | `drw.rs:1942-1949` — `self.client_icon.take()` drops old pixmap/picture |
| Drop cleanup | ✅ PASS | `drw.rs:2157-2162` — `Drop` impl frees cached icon |

---

### C8: MPRIS Expanded Panel — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| Expanded path in draw_bars | ✅ PASS | `wm.rs:8825-8851` — when `mi == selmon && mpris_hovered && mpris.present`: calls `stack_mpris_bar(mi, true)`, places marker, draws `drw.mpris_panel()` at 2x height, unmaps marker on collapse |
| Panel composition | ✅ PASS | `drw.mpris_panel()` at `drw.rs:1701` — draws border, background, optional artwork+gradient, controls, slider, volume text, and runs via `paint_runs(..., expanded=has_art)` |
| Expanded background transparency | ✅ PASS | `drw.rs:1219` — `if expanded && run.bg == CLRBORDER { [0.0; 4] }` makes background fully transparent so artwork shows through |
| Collapsed path preserved | ✅ PASS | `wm.rs:8852-8878` — normal status rendering with `drw.status()` (custom) or `drw.status_runs()` (typed), scroll and progress threaded through |
| Marker window state | ✅ PASS | `set_mapped(marker_win, ...)` correctly toggles; `stack_mpris_bar` called on both enter and exit |
| Cache invalidation on expand | ✅ PASS | `self.bar_drawn.borrow_mut().remove(&rightwin)` when panel is expanded — prevents stale cache from showing collapsed status in expanded state |

---

### C9: Custom Status Strings — PASS

| Property | Result | Evidence |
|----------|--------|----------|
| Custom path in draw_bars | ✅ PASS | `wm.rs:8869` — `if let Some(custom) = &status.custom { self.drw.status(...) }` |
| `drw.status()` implementation | ✅ PASS | `drw.rs:1158` — draws CLRBORDER rect, calls `status_contents()` which parses `StatusToken`s and renders with colors, scroll, rects, etc. |
| Typ path in draw_bars | ✅ PASS | `wm.rs:8874` — `else { self.drw.status_runs(...) }` |
| `drw.status_runs()` implementation | ✅ PASS | `drw.rs:1166` — draws CLRBORDER + scheme_norm background, then calls `paint_runs()` with `status.runs()` — typed runs, no markup |
| Token parser unchanged | ✅ PASS | `status::parse_status()` at `services/status.rs:369` handles `^c`, `^b`, `^d`, `^m`, `^M`, `^f`, `^r` — same as legacy |
| Runs builder | ✅ PASS | `Status::runs()` at `services/status.rs:113` — CPU, memory, WiFi, battery runs with proper colors and battery gauge markers |

---

## Summary Table

| Check | Result | Notes |
|-------|--------|-------|
| **C1: `draw_bar()` pipeline** | ❌ **FAIL** | `draw_bar()` exists but is never called in production. `draw_bars()` still uses 34 direct `self.drw.*` calls. |
| **C2a: `tags_commands`** | ✅ PASS | Geometry, colors, underlines, layout symbol all match legacy |
| **C2b: `title_commands`** | ✅ PASS | Icon path, launcher fallback, lpad handling all correct |
| **C2c: `kb_commands`** | ✅ PASS | Background and text placement match |
| **C2d: `clock_bar_commands`** | ✅ PASS | Border + inner background, height guards correct |
| **C2e: `status_commands`** | ❌ **FAIL** | Placeholder stub — returns empty vec! |
| **C2f: `center_commands`** | ❌ **FAIL** | Placeholder stub — returns empty vec! |
| **C3: `execute_commands`** | ✅ PASS | FillRect, Image, GlyphRun all handled correctly; unsupported commands rejected |
| **C4: Scroll state threading** | ✅ PASS | Scroll correctly threaded through `draw_bars()` → `drw.*` methods → `paint_runs` → `scroll_text` |
| **C5a: `tag_at` hit test** | ✅ PASS | BORDERPX offset, index computation, out-of-range all correct |
| **C5b: `mpris_transport_hit`** | ✅ PASS | All transport button regions match legacy |
| **C6: Metrics/widths** | ✅ PASS | `tags_width`, `bar_widths`, center_width all match legacy formulas |
| **C7: Icon caching** | ✅ PASS | `CachedClientIcon`, `client_icon_picture`, and `execute_commands` Image validation all correct |
| **C8: MPRIS expanded panel** | ✅ PASS | Expanded/collapsed paths both correct; marker window managed; artwork shows through |
| **C9: Custom status strings** | ✅ PASS | Custom path uses `drw.status()` with `parse_status`; typed path uses `drw.status_runs()` — both preserved |

---

## G3 Decision

### G3 = OPEN (unchanged from prior review)

The same critical gap identified by the prior independent review persists:

1. **`draw_bar()` pipeline not consumed by X11 adapter** — FAIL. The `draw_bar()` function at `src/ui/bar.rs:574` is dead code. The X11 adapter's `draw_bars()` still uses direct `self.drw.*` calls. Three of the seven G3 checks (R3 draw_bar pipeline) remain unpassed.

2. **Status and center command stubs** — FAIL. `status_commands` and `center_commands` in `src/ui/bar.rs` return empty vectors. These are documented as "Phase 3 placeholder" but remain unfilled.

3. **No visual/Picom regression evidence** — BLOCKED (per prior review).

4. **No performance baseline comparison** — MISSING (per prior review).

### What PASSED in this review

All structural checks that are testable in isolation PASSED:
- All section command generators (`tags`, `title`, `kb`, `clock_bar`) produce correct commands matching legacy geometry and colors.
- `execute_commands` correctly maps all supported commands to X11 primitives.
- Hit tests (`tag_at`, `mpris_transport_hit`) match legacy behavior exactly.
- Metrics/width formulas are identical.
- Icon caching is preserved.
- MPRIS expanded panel logic is unchanged and correct.
- Custom status strings use the legacy path.

### Required Remediation

1. **Wire `draw_bar()` into `wm.rs::draw_bars()`** — Replace the 34 direct `self.drw.*` calls with `draw_bar()` and then execute the returned commands. This is the blocker identified by R3.

2. **Fill `status_commands` stub** — Implement the status/ticks painting as commands (FillRect for background, GlyphRun/BatteryGauge/etc. for runs).

3. **Fill `center_commands` stub** — Implement the visualizer chrome and clock text overlay as commands.

4. **Run visual regression on live desktop** — Picom visual comparison still blocked.

5. **Run performance comparison** — CPU/RSS baseline comparison still missing.
