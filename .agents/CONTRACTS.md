# Shared contracts (Phase 2 baseline, to evolve by reviewed PRs)

Derived from `.agents/PHASE2_PLAN.md` and Phase 1/2 evidence. These are implementation contracts for Phases 3–6; changes require recorded evidence and independent review. External Picom remains X11-only and unmodified.

## Ownership and dependency direction

- `app` orchestrates lifecycle/event routing; may depend on `core`, `config`, `ui`, `render`, `services`, `platform`.
- `core` owns shared state/types/policy/actions/geometry/tree/tags; must not depend on X11, Smithay, EGL/GL/Vulkan, Xft, PipeWire, zbus implementation handles.
- `config` is the single typed source of compile-time/current settings, bindings, and effect-rule semantics; no duplicate bar/policy constants per backend.
- `ui` owns shared bar/overlay models, measurement use, layout/hit regions, and `draw_bar`; no direct X11 or Wayland calls.
- `render` owns backend-neutral render command types, resource IDs, clipping/opacity/transform/color conventions, damage/effect descriptions, and renderer/measurement traits.
- `render::effects` (single named owner per work package) owns the Phase 3 renderer-neutral effect/order seam and Phase 5 backdrop graph construction, glass/blur/transition shader pipelines, effect damage expansion math, and predeclared visual-tolerance reference harnesses. Backends/UI must not duplicate effect math.
- `services` owns audio/MPRIS/notifications/bridge message logic and lifetimes independent of display backend.
- `platform::x11` and `platform::wayland` own native handles, event loops/adapters, window/surface/output/input/buffer lifecycle, and presentation. No wholesale import of external `rwm-bk`/`rwm-bk-2` port code.

## Core data and state contracts

- Opaque stable IDs for clients, outputs, surfaces, resources, and UI elements; native handles live only in backend maps.
- `AppState`/shared models own outputs, tag sets, layout trees, client records, focus/stack ordering, floating/fullscreen/iconified policy, layers, UI state; serialized state transitions on owner/event-loop thread.
- Geometry uses explicit logical rects/clip/clipping/scale/transform with shared rounding rules; layout, hit-testing, and rendering use the same computed geometry.
- `Action` vocabulary/keymap shared; backend input normalized to key/pointer/gesture/seat events. Preserve existing X11 bindings/behavior; report backend-only gaps explicitly.
- Platform requests are asynchronous: emit request, return observations/success/failure as events; policy never assumes success.
- Each output independently owns tag selection, layout view, damage history, presentation scheduling, and plane/scanout policy; no global frame barrier.
- One injectable monotonic clock owned by shared app/state drives both animation elapsed time and the existing 16 ms bar cadence (production `std::time::Instant`; tests controllable). No separate animation vs bar clocks; animations advance only when required.
- Damage expansion contract: blur/glass damage expands by Picom-equivalent blur size with buffer-age diffing. Verified Picom `backend/gl/blur.c:1507-1513` expands the intermediate region by `max(blur_expand, ceil(strength*3.6), noise_radius)` (the terms are a maximum, not a sum; dual-kawase strength 6 gives `expand=49`). Glass strength/aberration/distance/zoom/zoom-follow-mouse/anchor/blur-gradient changes force full damage (details/tolerances verified in Phase 5 against `PICOM_COMPATIBILITY.md`; Phase 3 seam only, no X11 behavior change).

## Configuration/rules/effects contracts

- Single typed configuration initially from compile-time constants/static keymap; no implicit runtime parser.
- Picom-compatible rule semantics for later native effects: all matching rules fold (later explicit fields override earlier; sentinel unknown falls through); animation per-trigger first-set selection; normalized metadata selectors include class/instance, window type, role, focused, fullscreen, override-redirect, geometry, PID, name, properties; preserve literal observed rules/quirks.
- Phase 3 exposes a renderer-neutral effect-description/order seam only; X11 appearance remains external Picom. Phase 5 implements enabled Picom config effects on native Wayland, not arbitrary Picom config compatibility.

## Measurement/UI/render contracts

- Text/font measurement returns shaped runs, advances, extents, cache keys for font/scale/context; layout uses the same measurement used for drawing/hit testing.
- One bar model + `draw_bar`: measure → layout → emit commands + hit regions. Shared across backends; tags/title/status/clock/MPRIS/dock/OSD use shared models/primitives.
- Render commands: ordered/clipped fills, borders, rounded geometry, images/icons, glyph runs, opacity/transforms/composition, stable resource IDs, explicit premultiplied/color conventions; commands express intent, not native handles.
- Renderer adapter prepares resources, consumes commands/damage, reports completion/errors; explicit capabilities/fallback prevent silent output changes; preserve direct/native fast paths.
- Phase 3 X11 adapters preserve text metrics/clipping/ordering/caches/window identities/presentation paths; single shared UI logic per component; no duplicate bar implementations.
- Phase 5 rule/animation parity tests must prove all-matching rules fold (later explicit fields override earlier; sentinel unknown falls through; not first-match-wins), first-set animation selection per trigger, and cubic-bezier solver parity for authoritative transition curve `(0.5,0.0,0.5,1.0)` over 200 ms with predeclared numeric tolerance. Low-precision vs reference glass-pass numeric comparison is required before Gate 5.

## Platform boundary contracts

- Narrow interfaces/messages (not one oversized backend trait): outputs/modes/scale/transform/hotplug/feedback; client/UI surface create/map/configure/ack/commit/focus/stack/destroy; seat/input/cursor/fallback; clipboard/primary/DND/capture/permissions; buffers/DMA-BUF/sync/damage/presentation; capabilities/effects requests.
- Backend owns/destroys native handles on event-loop thread; shared state uses IDs. Buffer lifetime through presentation/release; honor explicit fences/errors. Surface configure/commit nonblocking.
- Wayland: advertise only implemented/tested protocols; Smithay 0.7.x + calloop, GLES initial renderer; verify pin/patch strategy, DRM/planes/cursor/async/tearing/explicit sync/damage/XWayland/input/session/capture.

## Services and IPC

- Audio (PipeWire), MPRIS/zbus, notifications, Unix JSON bridge remain shared services with controlled worker→loop messaging; preserve existing external behavior/nonblocking drains; no implicit generic HTTP/stdin IPC.
- X11 tray XEMBED and XWayland selection paths isolated as platform specifics until equivalent Wayland protocols are tested.

## X11 compatibility contract (Gate 3)

- Preserve observed X11 surfaces/quirks: override-redirect/InputOnly windows, names, WM_CLASS values (`dwm`, `dwm-clock-ex`, `dwm-mpris-volume-marker`, `dwm-finder-marker`, `dwm-dock-panel`, `dwm-dock-icons`, center `finder`/`clipboard`/`notification`/`notification-history`/`state-notify`/`dwm`), dock trigger WM_NAME-only mismatch, absence of own-window EWMH type/strut/skip atoms, stacking/focus/tray behavior. Do not "fix" selector quirks without approval/tests.
- Named fixture owner/task assigned before extraction. Regression coverage: golden model/layout/measurement/hit tests, X11 property/selector fixtures (all observed WM_CLASS selectors; dock-trigger WM_NAME-only mismatch documented/preserved; absence of own-window EWMH type/strut/skip; center-class switching race check; text metrics/window identities preserved), isolated Xvfb functional tests, XRender/GL/Vulkan path tests, performance baseline comparison; external Picom untouched.

## Wayland contract (Gate 4/5)

- Implement and advertise tested xdg-shell, outputs, seats/XKB, selection/primary/DND, layer-shell/decorations where required, XWayland, capture/protocols only with policy and tests; native DRM/KMS per-output compositor, atomic test/submit, primary/overlay plane eligibility, hardware cursor + software fallback, DMA-BUF, explicit sync, async/tearing with safe fallback, damage/buffer-age, frame callbacks/presentation feedback, nonblocking configure/commit, hotplug/VT/session recovery.
- Phase 5 backdrop/effects graph preserves Picom backdrop provenance, masks/SDF corners, premultiplied alpha, sampling/precision, damage expansion (including `ceil(strength*3.6)` + noise radius and full-damage parameter changes), rule/animation semantics, UI selectors; GLES-compatible pipeline; visual comparison with predeclared tolerances. Unverified Picom items (saved-image-blend geometry change, animation-frame damage, workspace fly-out, XDamage interaction) resolved with reference evidence or explicitly scoped out by recorded decision before Gate 5; otherwise Gate 5 blocks.
- Gate 4 per-output damage test: independently damage two outputs with differing client sizes and verify no cross-output damage bleed.

## Test/ownership contracts

- Every task: read memory/contracts → separate branch/worktree ownership → tests/debug/release builds → independent review/fixes → regressions → stage commit/memory update.
- Headless Xvfb baseline (`Xvfb :99 -screen 0 1280x720x24`, `DISPLAY=:99 cargo test --offline --quiet`) verified 260 pass/1 ignored at base; full real-GPU/display tests separate and non-destructive; untestable required items block gate rather than waive.
- Never merge `main`; external dirty trees/read-only Picom refs unchanged.
