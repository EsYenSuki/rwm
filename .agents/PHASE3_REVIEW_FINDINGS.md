# Phase 3 Static Review — Findings

**Date:** 2026-12-28  
**Reviewer:** Non-OpenAI Phase 3 static orchestrator  
**Scope:** STATIC ONLY — layout/shared computation analysis + safety design for quarantine replacement  
**Branch:** `refactor/phase3-remediation` at `4dbe92c`

---

## 1. Shared Layout Computation — Production Code Evidence

### 1.1 Core (Backend-Neutral) — ✅ Fully Shared

| Module | Content | Files/Functions |
|--------|---------|-----------------|
| **Geometry** | `Rect`, `Gaps`, `first_len`, `inset`, `resize_rect`, `resize_edges`, `edge_zones`, `corner_zone_rows`, `ZONE_EDGES` | `src/core/geometry.rs` (all functions) |
| **Tree** | `Node` enum, binary split tree layout engine, `layout()`, `insert()`, `remove()`, `swap()`, `resize_tiled()`, `split_for_drop()`, `append()`, `axis_items`, `set_axis_items`, `scale_items`, `collect_path`, `apply_axis`, `apply_plan`, `rescale_subtree`, `axis_total`, `axis_len`, `prepare_for_drag`, `insert_in_gap`, `insert_at_edge` | `src/core/tree.rs` (all pub functions) |
| **Actions/Keymap** | `Action` enum (all 40+ variants), `Key`, `Direction`, `GapScope`, `bindings()` (83 bindings), keysym constants, modifier masks | `src/core/actions.rs` (all functions/const) |
| **Rules** | `Condition`, `Metadata`, `Rule`, `Trigger`, `RuleMatch` — Picom-compatible rule matching | `src/core/rules.rs` |
| **Render Commands** | `Frame`, `Command` enum (FillRect, Border, RoundedRect, Image, GlyphRun, Gauge, ScrollText, Clip/Opacity/Transform), `Color`, `ResourceId` — renderer-neutral, no X11/Wayland | `src/render/commands.rs` (all) |
| **Text Measurement** | `TextMeasure` trait, `FixedMetrics` — shared measurement used by layout and draw | `src/render/text.rs` |
| **Effects** | `EffectRule`, `Animation` — renderer-neutral effect description/order | `src/render/effects.rs` |
| **Damage** | Damage tracking types | `src/render/damage.rs` |
| **Bar Model** | `BarWidths`, `BarPlacement`, `BarLayoutInput`, `BarWidthsInput`, `BarIcon`, `BarCommands`, `bar_widths()`, `place_bar()`, `draw_bar()`, section command generators (`tags_commands`, `title_commands`, `kb_commands`, `status_commands`, `clock_bar_commands`, `center_commands`), hit testing (`tag_at`, `mpris_transport_hit`), `centered_bar_x`, `clock_bar_rect`, `clock_text_width` | `src/ui/bar.rs` (all) |
| **OSD** | Shared OSD chrome (volume/brightness indicator) | `src/ui/osd.rs` |
| **Status** | Battery gauge height/width, shared status model | `src/ui/status.rs` |
| **Animation** | Animation primitives | `src/ui/anim.rs` |
| **Compatibility layer** | `tree::Window` → `LeafId` alias, re-exports core geometry/tree/actions to legacy import paths | `src/tree.rs` |

**Verdict:** Core geometry, tree layout, actions/keymap, render commands, bar layout model, and effects are all backend-neutral and compile with zero X11/Wayland dependencies.

### 1.2 X11-Specific — NOT Shared (Platform Boundary)

| Area | Files/Functions | Coupling Type |
|------|-----------------|---------------|
| **Wm struct & event loop** | `src/wm.rs` — `Wm::new()`, `handle()`, `refresh()`, `wait_event_with_touchpad()`, `present_ready_frames()` | Full X11 bindings via `x11rb`, `x11::xlib`, `x11::xrender`, `x11rb::protocol::*` |
| **Monitor geometry** | `src/main.rs` `monitor_rects()` — `randr::get_monitors()`, clamping to `XSetScreenSize` | RandR X11 extension |
| **Window management** | `src/wm.rs` `manage()`, `manage_on()`, `unmanage()`, `resize()`, `moveclient()`, `zoom()`, `view()`, `toggleview()`, `tag()`, `toggletag()`, `viewall()`, `tagall()` | X11 protocol round-trips, ICCCM/EWMH atoms |
| **Bar window creation** | `src/wm.rs` `create_monitor_ui()` — X11 window creation, colormaps, visuals, shape extension | X11 window system |
| **Focus management** | `src/wm.rs` `focus()` — `set_focus_window()`, `update_active_window()`, X input focus, `WM_TAKE_FOCUS`, `InputFocus::PARENT` | X11 keyboard focus protocol |
| **Floating policy** | `src/wm.rs` `wants_floating()`, `floating_geometry()`, `constrain_size()`, `gravity_offset()` — policy is neutral, but geometry application uses X11 ConfigureWindow | Policy is shared; placement is X11 |
| **Fullscreen** | `src/wm.rs` `apply_layout()` — fullscreen stack, per-monitor fullscreen `Rect` | Fullscreen via X11 ConfigureWindow |
| **Workspace/tag switching** | `src/wm.rs` `apply_layout()` — tag set → `layout_mon()` → tree → configure windows | EWMH `_NET_WM_DESKTOP` via X11 |
| **Layout per monitor** | `src/wm.rs` `layout_mon()` — calls `core::tree::Node::layout()` with monitor geometry | Layout computation is shared; geometry input is X11 |
| **Work area** | `src/wm.rs` `update_workarea()` — `_NET_WORKAREA` via X11, strut reading from `read_strut()` | X11 EWMH |
| **Key binding matching** | `src/keys.rs` — XKB event decoding via `xlib::XkbLookupKeySym()`, keymap via x11rb | X11/XKB event processing |
| **Bar rendering** | `src/drw.rs` `Drw` — Xft/XRender drawing, `drawbar()`, `rect()`, `text()`, `clock_text()`, `title()`, `exec_commands()` | Xft/XRender rendering |
| **Bar adapter** | `src/wm.rs` `resize_bar_win()`, `exec_commands()` wrapper — calls `ui/bar.rs` `place_bar()` then X11 draws per window | X11 adapter pattern (shared layout → X11 execution) |
| **Tray/XEMBED** | `src/tray.rs` — XEMBED protocol | X11 |
| **Touchpad swipe** | `src/wm.rs` — libinput integration, `wait_event_with_touchpad()` | Linux input subsystem |
| **DPI/scaling** | `src/config.rs` `enable_hidpi()`, `update_hidpi()` — X11 RandR DPI queries | X11 |
| **Vulkan backend** | `src/vk.rs`, `src/vk_render.rs`, `src/egl.rs`, `src/gl.rs`, `src/gl_api.rs` — Vulkan zero-copy rendering | Vulkan/DRI3 |
| **Dim/gamma** | `src/dim.rs` — CRTC gamma/dim via X11 | X11 |
| **Finder** | `src/finder.rs` — X11 window creation for popup/overlay | X11 |
| **Notification popup** | `src/notification.rs` — X11 window for overlay popup | X11 |
| **Dock** | `src/dock.rs` — X11 windows for auto-dock | X11 |
| **Clock GL text** | `src/clock.rs` `ClockGl` — EGL/GL text rendering | OpenGL/EGL |

### 1.3 What's Shared, What's X11-Only — Summary

```
SHARED (backend-neutral):
├── core/geometry.rs   — Rect, Gaps, edge/corner math, resize_edges, edge_zones
├── core/tree.rs       — Binary split tree layout (HYBRID/DRIPPLE), resize, gap insert, edge drop
├── core/actions.rs    — Action enum, keymap, bindings (83), Direction, GapScope, keysym constants
├── core/rules.rs      — Picom-compatible rule matching
├── render/commands.rs — Renderer-neutral Command enum, Frame, Color, ResourceId
├── render/text.rs     — TextMeasure trait, FixedMetrics
├── render/effects.rs  — EffectRule, Animation (shared description)
├── render/damage.rs   — Damage tracking
├── ui/bar.rs          — Full bar layout model: bar_widths, place_bar, draw_bar, section commands, hit tests
├── ui/osd.rs          — Shared OSD chrome
├── ui/status.rs       — Shared status/battery
├── ui/anim.rs         — Animation primitives
└── tree.rs            — Compat layer (Window = LeafId)

X11-ONLY (platform boundary):
├── wm.rs              — Wm struct, event loop, handle(), manage(), focus(), apply_layout(), arrange()
├── main.rs            — monitor_rects() via RandR, main event loop, signal handling
├── drw.rs             — Xft/XRender drawing primitives
├── keys.rs            — XKB event decoding
├── bar.rs             — Metrics (font_h, lrpad, text_width via Xft)
├── tray.rs            — XEMBED tray
├── dock.rs            — X11 dock windows
├── finder.rs          — X11 finder popup
├── notification.rs    — X11 notification popup
├── vk.rs/vk_render.rs — Vulkan rendering backend
├── egl.rs/gl.rs/gl_api.rs — OpenGL/EGL text rendering
├── dim.rs             — X11 CRTC dim/gamma
├── mpris.rs           — D-Bus MPRIS client
├── rwm_bridge.rs      — Unix JSON bridge
├── sound.rs           — PipeWire/sound via pactl
├── clipboard.rs       — X11 clipboard
├── status.rs          — System status polling (pactl, light, free)
└── config.rs          — Runtime DPI config (X11 RandR queries), plus shared constants
```

### 1.4 Remaining X11-Only Tiling/Geometry/Policy Areas

**No X11-only tiling remains.** The tiling tree (`core/tree.rs::layout()`) is fully backend-neutral. What's left:

| Area | Status | Notes |
|------|--------|-------|
| Tiling tree layout | ✅ Shared | `core/tree.rs::layout()` — binary split, no X11 |
| Resize of tiled windows | ✅ Shared | `core/tree.rs::resize_tiled()` — ratio manipulation |
| Gap computation | ✅ Shared | `core/geometry.rs::Gaps`, `inset()`, `effective_gaps()` policy |
| Monitor geometry | ⚠️ X11 input only | `main.rs::monitor_rects()` via RandR; geometry type (`Rect`) is shared |
| Work area | ⚠️ X11 input only | `wm.rs::work()` — uses monitor rect (shared); strut via X11 `_NET_WM_STRUT` |
| Bar position/policy | ⚠️ X11 adapter | `wm.rs::update_bar_pos()` — `FLOATBAR`/`TOPBAR` policy is in `config.rs` (shared); bar window placement is X11 |
| Floating geometry policy | ✅ Shared | `wm.rs::wants_floating()` — policy rules; placement via X11 ConfigureWindow |
| Focus policy | ⚠️ X11 execution only | `wm.rs::focus()` — selection logic is monitor-local (shared); actual focus via X11 SetInputFocus |
| Workspace/tag switching | ⚠️ X11 execution only | Tag selection is bitset (shared); mapping/unmapping via X11 ConfigureWindow/MapWindow |
| Fullscreen policy | ✅ Shared | Per-monitor fullscreen stack; fullscreen Rect is shared geometry |
| Bar layout model | ✅ Shared | `ui/bar.rs` — `draw_bar()` produces placement + commands, fully neutral |
| Bar rendering | ⚠️ X11 only | `drw.rs` — Xft/XRender pixel rendering; adapter pattern via `execute_commands()` |
| Keybindings | ⚠️ X11/XKB decoding | `keys.rs` — action vocabulary is shared; key event → keysym decoding is X11 |

### 1.5 Priority Gaps for Wayland Migration

| Priority | Gap | Impact |
|----------|-----|--------|
| **P0** | `wm.rs` — `Wm` struct is monolithic X11 event handler (3000+ lines) | Needs splitting into platform-agnostic AppState + platform handlers |
| **P0** | `main.rs::monitor_rects()` — RandR-only monitor discovery | Needs Wayland output events or input geometry |
| **P0** | `keys.rs` — XKB event decoding | Needs input protocol abstraction |
| **P1** | `bar.rs::Metrics` — Xft font measurement | Needs fontconfig/text backend abstraction |
| **P1** | `drw.rs` — Xft/XRender rendering | Needs render backend trait |
| **P2** | `wm.rs` — EWMH atom population | Needs protocol-specific atom management |
| **P2** | `wm.rs` — `_NET_WORKAREA` / strut | Needs platform-specific workarea |
| **P2** | Touchpad swipe — libinput integration | Needs input event abstraction |
| **P3** | Tr/XEMBED, dock, finder, notification windows — all X11 window creation | Needs platform-specific surface creation |

---

## 2. Safety Design — Quarantine Replacement

### 2.1 Current State Assessment

The quarantine (g3-client.py + harness-g3.sh stubbed to exit 77) is **effective but insufficient** for long-term safety:

**Strengths:**
- Both files are truly minimal — no imports beyond sys (Python), no subprocess, no X11, no display references
- Unconditional exit 77 means zero execution paths exist
- Clear documentation of what was unsafe and why
- MD5 hashes of pre-quarantine versions preserved
- Previous results (32/32 PASS) marked UNTRUSTED and discarded

**Gaps:**
1. No mechanism prevents a future developer from "fixing" the stubs without review
2. No CI gate enforces stub state
3. No alternative test strategy exists to replace G3 tests
4. No documentation of what tests are needed (not just harness safety, but test coverage)
5. No staged rollout plan (stub → guarded → safe → enabled)

### 2.2 Proposed Safety Design for Safe Replacement

> **Note:** This is a design document only. No implementation is provided.

#### 2.2.1 Hard Isolation Requirements

| Requirement | Rationale |
|-------------|-----------|
| Disposable separate VM without host mounts | Prevents any test code from accessing host filesystem, display, or session |
| No display or session sharing from host | Elimnates risk of accidental X11/Wayland connection to production display |
| Short-lived private authenticated display | Each test run gets its own ephemeral Xvfb with auth token, destroyed immediately after |
| No host launch or cleanup from test code | Test code must not spawn or terminate host processes |
| Synthetic test clients only | No real applications; use X11 protocol-level synthetic clients with known-safe properties |
| No terminal or autostart | Terminal emulators forward display sessions; autostart propagates environment |
| No ambient credentials/process enumeration | Do not inherit DISPLAY, WAYLAND_DISPLAY, XDG_SESSION_ID, or enumerate host PIDs |
| No broad signals/PID files/signals | Use explicit PIDs from child tracking with ownership verification |
| Fail closed | If isolation check fails, tests must abort rather than proceed unsafely |

#### 2.2.2 Required Test Architecture for Safe Replacement

1. **VM-boundary testing**: G3 tests must run inside a disposable VM/container with no host mounts
2. **Dedicated display server**: Test VM runs Xvfb internally, no host display access
3. **Synthetic client framework**: X11 protocol-level test client that creates windows, sends events, reads properties — no xdotool, no subprocess to real binaries
4. **PID ownership chain**: Test launcher creates child process tree, tracks PIDs via file descriptor inheritance, never reads arbitrary PIDs from files or pgrep
5. **No xdotool**: Use X11 `XSendEvent` with specific window IDs, never global key injection
6. **No XKillClient**: Use `WM_DELETE_WINDOW` or protocol-safe destruction
7. **No broad kill**: Only kill PIDs from the owned child process tree
8. **Authenticated display**: Xvfb started with `-auth` and `-listen tcp` only within VM
9. **Post-test cleanup**: VM destroyed, not just processes killed

#### 2.2.3 Static Safety Checks (for CI gate)

| Check | Method |
|-------|--------|
| No X11 imports in test harness | grep for `xlib`, `xrandr`, `xdotool`, `XKillClient`, `XSendEvent` |
| No subprocess calls | grep for `subprocess`, `os.system`, `os.popen` |
| No kill/pkill/killall | grep for `kill`, `pkill`, `killall`, `terminate`, `SIGUSR` |
| No pgrep | grep for `pgrep` |
| No PID file reads | grep for `/tmp/rwm_test_pid`, `/tmp/*.pid` |
| No hardcoded display | grep for `DISPLAY.*:10[0-9]`, `DISPLAY.*:0`, `DISPLAY.*:1` |
| No cross-directory binary paths | grep for `/home/hi/`, `target/release/rwm` |
| No terminal launch | grep for `kitty`, `alacritty`, `xterm`, `gnome-terminal` |
| Stub file integrity | MD5 hash check of g3-client.py and harness-g3.sh against known-safe values |

#### 2.2.4 Staged Rollout Plan

1. **Stage 0** (current): Stubs, exit 77, no execution — ✅ Complete
2. **Stage 1**: Write synthetic X11 test client (protocol-level, no subprocess) — design only, no implementation
3. **Stage 2**: Write harness that uses synthetic client + dedicated Xvfb in isolated context — design only
4. **Stage 3**: CI gate enforcing all static safety checks — design only
5. **Stage 4**: VM/container deployment plan — design only
6. **Stage 5**: Operator review and approval before any execution — design only

### 2.3 Independent Review Summary (from subagent)

The independent static review subagent (session: `ses_d42797900ffeeM6OMcZzlEx78N`) is concurrently reviewing the quarantine documentation, stub files, and safety requirements.

### 2.4 Known Limitations of This Review

- This is a **static analysis only** — no code was executed, built, or tested
- The analysis is based on current code at `4dbe92c` on `refactor/phase3-remediation`
- Future changes may introduce new X11 coupling or unsafe patterns
- No review of dependency security (x11rb, x11, input, etc.) was performed
- No review of the Vulkan backend security was performed (separate concern)
- The safety design is a **planning document** — no implementation is provided per assignment constraints

---

## 3. File Evidence

### 3.1 Quarantined Files

| File | State | Safe? |
|------|-------|-------|
| `tests/g3-client.py` | Stub, exit 77, no imports beyond sys | ✅ Safe |
| `tests/harness-g3.sh` | Stub, exit 77, no execution | ✅ Safe |
| `.agents/G3_CLIENT_QUARANTINE.md` | Documentation preserved | ✅ Safe |
| `.agents/SAFETY_DIRECTIVE.md` | Safety rules documented | ✅ Safe |

### 3.2 Core Shared Files (No X11 Dependencies)

| File | Dependencies |
|------|-------------|
| `src/core/geometry.rs` | std::collections::HashSet only |
| `src/core/tree.rs` | core::geometry, std::collections::HashSet |
| `src/core/actions.rs` | None (keysym values are plain u32 constants) |
| `src/core/rules.rs` | None |
| `src/render/commands.rs` | tree::Rect only |
| `src/render/text.rs` | None |
| `src/render/effects.rs` | None |
| `src/render/damage.rs` | None |
| `src/ui/bar.rs` | bar constants, config constants, render commands, tree::Rect |
| `src/ui/osd.rs` | config constants |
| `src/ui/status.rs` | config constants |

### 3.3 X11-Coupled Files (Need Platform Abstraction)

| File | Primary X11 Dependencies |
|------|-------------------------|
| `src/wm.rs` | x11rb, x11::xlib, x11::xrender, all X11 protocol modules |
| `src/main.rs` | x11rb, RandR, xlib, signal handlers |
| `src/drw.rs` | x11::xlib, x11::xrender, Xft |
| `src/keys.rs` | x11::keysym, x11::xlib (XkbLookupKeySym) |
| `src/bar.rs` | Xft font measurement (TextExtents, XftDraw) |
| `src/tray.rs` | XEMBED protocol |
| `src/dock.rs` | X11 window operations |
| `src/finder.rs` | X11 window operations |
| `src/notification.rs` | X11 window operations |
| `src/dim.rs` | X11 CRTC operations |
| `src/mpris.rs` | D-Bus (zbus) |
| `src/rwm_bridge.rs` | Unix domain socket IPC |

---

**END OF REVIEW**
