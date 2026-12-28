# Phase 2 architecture and migration plan

Status: persisted by orchestrator on 2026-12-28 from the single authorized `openai/gpt-6.1-terra` planning response (session `ses_d43253970ffeFk4DQQTdgJXeQ6`). Planning-only call; no repository exploration, tool use, docs writing, operations, or implementation by the architect. Independent non-OpenAI review recorded in `workers/W15-plan-review.md`. Architect session is ended; no further OpenAI calls unless the user-authorized escalation conditions are met and recorded.

## 1. Decisions and invariants

### Architecture

- Use **one Rust repository and one application**, with shared core, configuration, actions, UI, `draw_bar`, and render-command definitions. Backend adapters own platform resources and translate platform events/rendering operations; they do not own separate tiling, bar, or configuration implementations.
- Choose **Smithay 0.7.x with calloop** for the native Wayland compositor. It is available offline, has relevant protocol and DRM/KMS support, and provides a practical route to per-output composition and XWayland. Pin the exact revision only after a reproducible build and capability review. Use **GLES as the initial native compositor renderer**, with a renderer-neutral command boundary that permits later Vulkan work. Preserve existing X11 XRender, EGL/GL, and Vulkan paths; do not force them through a new GPU implementation.
- Use existing X11 event-loop integration during Phase 3. Integrate Smithay/calloop for Wayland in Phase 4 rather than replacing the X11 loop as a prerequisite. Both feed the same shared event/action interfaces.
- External Wayland trees (`rwm-bk`, `rwm-bk-2`) are **reconstruction evidence only**. Do not import either port wholesale, overwrite dirty work, or treat historical runs as current validation. Reimplement incrementally in this repository; review any narrowly selected adaptation, provenance, and licensing before use.

### Non-negotiable sequence

1. **Phase 3:** refactor and validate X11 completely.
2. **Phase 4:** implement and validate native Wayland.
3. **Phase 5:** implement and validate enabled Picom-compatible effects.
4. **Phase 6:** optimize and comparatively validate.

A failed or untestable required gate blocks the next phase; it is recorded, not waived. No implementation of native Wayland precedes the Phase 3 gate. Never merge `main`; use dedicated branches and worktrees.

### Target layout

Start with modules in the existing crate to limit churn; split crates only if dependency direction and build times justify it.

```text
src/
  core/       state, geometry, tree, tags, policy, actions, events
  config/     existing compile-time values, bindings, rules, effect settings
  ui/         bar, overlays, layout, hit testing, UI models
  render/     commands, text/icon contracts, damage, renderer interfaces
  services/   audio, MPRIS, notifications, bridge, service messages
  platform/
    x11/      X11 resources, events, properties, presentation adapters
    wayland/  Smithay compositor, protocols, DRM, input, presentation
  app/        orchestration, event routing, lifecycle
```

Keep existing module names or compatibility re-exports temporarily where that reduces risk. Dependency direction is `app → core/ui/services/platform`, with platform adapters using shared contracts; shared policy and UI must not depend on X11 or Smithay types.

## 2. Contracts and ownership

### Shared core and configuration

- **State:** `AppState` owns output models, tag sets, layout trees, client records, focus, floating/fullscreen/iconified policy, layers, and UI state. Stable opaque IDs identify clients, outputs, surfaces, and UI elements; backend handles remain in backend-owned maps.
- **Geometry:** explicit logical coordinates, output scale and transform, rectangles, clipping, and conversion/rounding rules. Layout and hit tests use the same computed geometry. Test negative coordinates, fractional scale, transforms, and output removal.
- **Actions and input:** one `Action` vocabulary and keymap, with backend input translated into normalized key, pointer, gesture, and seat events. Preserve existing X11 bindings and behavior; backend-only capabilities are reported explicitly, not silently emulated.
- **Configuration:** one typed shared configuration, initially populated from existing compile-time constants and static bindings. Do not invent a runtime parser as part of extraction. Effect rules retain field-wise last-matching precedence and separate first-set animation selection.
- **Policy:** pure or deterministically testable transitions accept state plus events/actions and produce state changes and platform requests. Platform observations and failed requests return as events; shared policy does not assume a request succeeded.

### Rendering and UI

- **Measurement contract:** a font/text service returns shaped runs, advances, extents, and cache keys for a specified font, scale, and rendering context. Backends may implement measurement differently, but layout consumes the same interface and measured result used for drawing and hit testing.
- **Render commands:** ordered, clipped primitives for fills, borders, rounded geometry, images/icons, glyph runs, opacity, transforms, and surface composition, with stable resource IDs and explicit color/alpha conventions. Commands express intent, not raw X11, EGL, or Smithay handles.
- **Renderer contract:** adapters prepare resources, consume commands and damage, and report completion/errors. Capability negotiation and explicit fallback prevent unsupported primitives from silently changing output. Preserve direct/native fast paths when semantically equivalent.
- **Effects/backdrop ownership:** a dedicated `render::effects` module (assigned one owner per work package) owns renderer-neutral effect/damage descriptions in Phase 3 and, in Phase 5, backdrop graph construction, glass/blur/transition shader pipelines, effect damage expansion, and predeclared visual-tolerance reference harnesses. No backend or UI module owns duplicate effect math.
- **Damage-expansion contract:** per-output damage is expanded in shared/effect math for blur/glass backdrops by the Picom-equivalent blur size (including `ceil(strength*3.6)` and configured noise radius), with buffer-age diffing; changes in glass strength/aberration/distance/zoom/zoom-follow-mouse/anchor/blur-gradient force full damage. Exact implementation and tolerances are verified in Phase 5 against PICOM_COMPATIBILITY.md; Phase 3 keeps the seam without altering X11 output.
- **UI:** one bar model and `draw_bar` pipeline: measure → layout → emit commands and hit regions. Tags, title, keyboard/status runs, clock, and interactive segments share the same computed layout. Finder, clipboard, notification, dock, and OSD similarly consume shared models and primitives, while backend surface creation remains native.

### Platform boundary

Define narrowly scoped interfaces/messages for:

- output discovery, modes, scale, transforms, hotplug, and presentation feedback;
- client and UI surface creation, mapping, configure/acknowledgment, commit, focus, stacking, and destruction;
- seat input, cursor shape and cursor-plane fallback;
- clipboard, primary selection, drag-and-drop, capture, and permissions;
- buffers, DMA-BUF import/export, synchronization, damage, and presentation;
- capability reporting and effects/composition requests.

Avoid one large "backend" trait that leaks platform concepts into policy. Model operations that are asynchronous as requests plus completion/failure events.

### Native resources, services, and testing seams

- Each backend owns and destroys native handles on the appropriate event-loop thread. Shared state retains opaque IDs, not borrowed native objects. Buffer lifetimes extend through presentation/release; explicit fences and failure paths must be honored.
- Audio, MPRIS, notifications, and the existing Unix JSON bridge remain shared services. Worker threads send bounded or otherwise controlled messages to the owner loop; preserve nonblocking drains and existing external behavior. Do not add generic HTTP or stdin IPC implicitly.
- Inject clocks, text measurement, platform requests, presentation feedback, and service messages in tests. Provide fake outputs/clients and a recording renderer for deterministic state, command, and hit-test assertions.
- **X11 compatibility contract:** inventory and regression-test actual window IDs/lifetimes, override-redirect and InputOnly behavior, names, `WM_CLASS`, properties, stacking, focus, tray behavior, and external Picom-visible selectors. Preserve observed behavior—including the dock-trigger selector mismatch—unless separately approved and tested. Do not modify Picom.
- **Wayland contract:** advertise only protocols and features actually implemented and tested. Define client-visible behavior for xdg-shell, outputs, seats, selection, layer-shell, XWayland, capture, and synchronization before exposing each capability.

## 3. State, rendering, and effects design

### State and event flow

The application loop serializes shared-state transitions. Platform events and service messages enter the same dispatcher; the dispatcher updates shared state, marks affected outputs/UI dirty, and emits platform operations. Backend maps associate shared IDs with native resources and remove them only when lifecycle obligations complete.

Each output independently owns its tag selection, layout view, damage history, presentation scheduling, and plane/scanout decisions. Global state coordinates cross-output focus and client movement without imposing a global frame barrier. **One injectable monotonic clock** is owned by the shared app/state layer and drives both animation elapsed time and the existing 16 ms bar cadence (production: `std::time::Instant`; tests: controllable clock). Animations advance only where required; there are not separate clocks for bars and animations.

### Frame construction

1. Collect state changes and per-output damage.
2. Measure text and assets through cached measurement services.
3. Compute shared UI geometry and hit regions.
4. Emit ordered render commands and surface/effect requirements.
5. Backend performs plane/scanout eligibility and testing, then either submits eligible surfaces or composites necessary commands.
6. Track buffer age, expanded damage, synchronization, presentation feedback, and release independently per output.

Preserve existing 16 ms bar cadence where needed, pixmap resize reuse, width/shape caches, guarded libinput dispatch, nonblocking message drains, and X11 Vulkan DMA-BUF/DRI3 path. Do not require command allocation, readback, full redraw, or cross-output synchronization on every frame.

### Effects architecture

Phase 3 establishes only a **renderer-neutral effect description and ordering seam** without changing X11 appearance. External Picom remains responsible for X11 effects.

In Phase 5, the native compositor evaluates the configured rule fold against normalized window metadata, then builds an ordered backdrop/effect graph. Preserve backdrop provenance, clipping/masks, premultiplied alpha, sampling, color/precision assumptions, buffer-age damage expansion, and transitions. Implement a dedicated GLES-compatible shader/pass pipeline; Picom's desktop GLSL cannot be assumed unchanged in Smithay's GLSL 100 shader path. Keep a reference implementation/test harness for comparison, not a separate UI.

Required target is enabled configuration and its rule/animation semantics, including applicable UI surfaces, not a claim of compatibility with every possible Picom configuration. Unverified saved-image blending, animation-frame damage, workspace fly-out behavior, and XDamage interactions require investigation before the Phase 5 gate.

## 4. Migration DAG and gates

### Common work protocol

1. Read current project memory and relevant contracts; define scope and ownership.
2. Assign an owner and separate branch/worktree. Separate independent work by contract or file ownership; do not integrate overlapping changes without coordination.
3. Add/update tests, build and test in debug and release, run applicable headless/integration checks.
4. Obtain an **independent review**, fix findings, rerun regressions.
5. Make a stage commit and update project memory with evidence, commands, limitations, decisions.
6. Integrate only into dedicated phase branch after review; never merge `main`.

Use non-OpenAI workers/orchestrator under model policy. Genuine architectural escalation only after attempted resolution and independent non-OpenAI review.

### Phase 3 — X11 refactor and regression gate

- **3.0 Baseline and safety:** reproduce debug/release builds and test failures; isolate/fix or properly environment-gate GL/Vulkan null-reference abort without masking real failures. Establish reliable headless suite and separate display/GPU suite. Capture X11 behavior, Picom-visible surface inventory, screenshots, event traces, and representative performance baselines in an isolated session. Assign a named owner/task for X11 compatibility regression fixtures (Picom-visible surface inventory, property/selector fixtures, isolated Xvfb functional/performance fixtures) before extraction so Gate 3 has concrete artifacts.
- **3.1 Contracts and pure extraction:** extract geometry/tree/tags, configuration constants, actions/keymap, rules and pure helper types behind compatibility re-exports. Verify unchanged layout, focus, hit zones, bindings.
- **3.2 State and service boundaries:** move ownership incrementally from `Wm` to shared models and backend resource maps. Separate service messages/lifecycle from X11 handles. Preserve thread/IPC behavior.
- **3.3 Shared UI and renderer seam:** extract measurement contracts, bar model/layout/hit regions, render commands. Rewire one UI component at a time through X11 adapters; preserve text metrics, clipping, ordering, caches, window identities, presentation paths. Introduce animation/effect descriptions only as needed for future shared contracts, no external Picom change.
- **3.4 X11 validation and performance:** exercise tiling, tags, monitor changes, floating/fullscreen/iconification, EWMH/ICCCM, tray, dock, finder, clipboard, notifications, audio/MPRIS, gestures, XRender/GL/Vulkan, DRI3, external Picom. Compare captured selectors, rendering, representative CPU/frame behavior; investigate regressions.
- **Parallelism:** after contracts agreed, pure core, service boundaries, UI inventory/tests, X11 compatibility fixtures on separate worktrees. Integration/resource ownership changes serialized where files/invariants overlap.
- **Gate 3:** clean debug/release builds; complete headless and required display/GPU suites pass without aborts; independent X11 functional, visual, selector, Picom, performance regression review passes. Independent review must verify all observed bar/dock/center WM_CLASS selectors match expected fixtures, the dock-trigger WM_NAME-only mismatch remains documented/preserved, no own-window EWMH type/strut/skip atoms appeared, center-class switching races are checked, and text metrics/window identities are preserved. Unavailable required hardware/display tests block, not waive. Only then start Phase 4.

### Phase 4 — Native Wayland

1. **Nested foundation:** pin/build Smithay; event loop, lifecycle, xdg-shell, shared state/actions/layout/UI, basic input, buffers, damage, frame callbacks. Validate with test clients in isolated nested compositor.
2. **Protocols and services:** seats/XKB, output metadata/scaling, layer-shell, decorations, selection/primary selection/DND, XWayland, required UI/service integration. Add capture/other protocols only with documented authorization and tested behavior. Advertise only implemented capabilities.
3. **Native DRM/KMS:** libseat/session, udev discovery/hotplug, per-output `DrmCompositor`, atomic test/submit, GBM/GLES, independent scheduling, damage/presentation feedback. Handle suspend/resume/resource recreation without blocking configure/commit.
4. **Fast paths/synchronization:** test primary and overlay plane eligibility/submission, hardware cursor with software fallback, direct scanout, async/tearing policy with safe sync fallback, DMA-BUF and explicit sync end-to-end. Never assume plane test/async request succeeds.
5. **Parity/safety:** validate multi-output focus/tag movement, interactive operations, clipboard/capture, XWayland, restart/session lifecycle, shared UI behavior. Record unsupported features explicitly rather than claiming parity.
- **Parallelism:** protocol/client fixtures, nested tests, hardware test design separate; DRM integration/shared lifecycle changes coordinated review.
- **Gate 4:** debug/release and headless/nested suites pass; independent functional/protocol review passes; required isolated hardware tests demonstrate per-output submission, plane testing, cursor fallback, damage, asynchronous fallback, explicit sync, nonblocking configure/commit, hotplug and VT/session recovery. Per-output damage-tracker tests independently damage two outputs with differing client sizes and verify no cross-output damage bleed. Actual multi-output, real-client direct scanout, relevant capture/clipboard paths require present hardware/evidence. Unavailable hardware blocks gate.

### Phase 5 — Enabled Picom-effects compatibility

1. Capture authoritative effective config, selector metadata, rule-fold fixtures, animation trigger precedence, reference frames from read-only Picom source/config. Preserve literal rule behavior including unusual selector tokens. Rule-fold parity tests must prove all-matching rules fold (later explicit fields override earlier; sentinel unknown falls through) rather than first-match-wins, and per-trigger animation selection is first-set. Transition curve is `(0.5,0.0,0.5,1.0)` over 200 ms; solver comparison against Picom curve is required (e.g. `<=0.001` output difference over the curve, predeclared before testing).
2. Build backdrop graph and implement rounded masks, shadows, opacity/frame opacity, dual-Kawase strength-6 pyramid, fused liquid glass, gradients, transitions, applicable animations. Port formulas/sampling semantics deliberately across shader versions/precision.
3. Implement damage expansion/invalidation for blur, glass parameter changes, animations, buffer age, backdrop changes. Validate direct-scanout blockers/restoration when effects cease.
4. Compare native output to reference captures across focus states, rules, UI surfaces, scales, motion, clipping, damage boundaries. Investigate unverified animation/compositing cases.
- **Gate 5:** debug/release, deterministic rule/math tests (including rule-fold/all-matching parity, animation trigger precedence, and cubic-bezier solver parity for `(0.5,0,0.5,1.0)` over 200 ms), a low-precision vs reference side-by-side glass-pass numeric comparison, GPU integration tests, and independently reviewed visual comparisons pass against predeclared tolerances/reference conditions. Enabled effects and applicable animation semantics accounted for; unexplained visual/damage differences block gate. Unverified Picom items (saved-image-blend geometry change, animation-frame damage, workspace fly-out, XDamage interaction) must be resolved with reference evidence or explicitly scoped out by recorded decision before Gate 5; inability to establish pass criteria blocks, not waives. X11 continues using unmodified external Picom.

### Phase 6 — Optimization and comparative validation

Profile before changing behavior. Optimize allocations, caches, damage, rendering passes, plane promotion, synchronization, idle scheduling while retaining per-output independence/correctness. Compare X11 baseline, refactored X11, native Wayland under equivalent workloads, recording hardware, output config, effects, power state, measurement method.

**Gate 6:** all prior regressions rerun; debug/release and hardware suites pass; independently reviewed CPU, frame pacing, latency, idle, scanout, visual/effect results meet budgets agreed from measured Phase 3 baselines, with no unexplained regressions. Historical FPS context only, not acceptance evidence.

## 5. Risks, decisions, evidence required

| Risk / decision | Mitigation and required evidence |
| --- | --- |
| Headless GL/Vulkan abort and incomplete baseline | Diagnose null-reference path; deterministic headless tests + isolated GPU tests. Skipped/crashing required test does not pass Gate 3. |
| Live X11 desktop and Picom | Use nested servers/compositors or separately scheduled isolated seat/session. No destructive live-desktop tests; explicit authorization for disruptive hardware session. |
| HDMI disconnected; VT/hotplug and multi-output unverified | Arrange connected outputs and isolated hardware window. Capture hotplug, unplug, mode change, suspend/resume, per-output presentation evidence before Gate 4. |
| Smithay version and prior async patch | Verify upstream APIs and actual atomic async behavior on pinned revision; justify minimal patch independently, document maintenance/fallback. Do not assume historical vendor patches required/sufficient. |
| Explicit sync, direct scanout, overlay planes | Test real buffers, fences, plane rejection/fallback, release timing, real clients; capability presence not proof. |
| Shared UI changes X11 metrics or selectors | Golden command/layout tests plus actual X11 property/visual/Picom regression captures. Preserve observed quirks unless separately approved/tested. |
| GLES precision and shader differences | Task: side-by-side numeric comparison of a glass pass at low precision vs Picom reference before Gate 5; compare controlled reference images/intermediate passes; document tolerances, formats, color/alpha handling, device-specific differences; predeclare tolerances before testing. |
| Effects versus scanout and damage | Explicitly test eligibility transitions, expanded damage (`ceil(strength*3.6)` + noise radius, full damage on glass-parameter changes), stale buffers, geometry-change animation damage not culled, saved-image-blend compositing during geometry change, animated/backdrop changes per output. |
| Protocol/security scope | Decide required protocol set and capture authorization policy before exposure; advertise only validated functionality. |
| Performance budgets | Agree representative workloads/thresholds from measured baseline before optimization acceptance; retain traces/environment details. |
| Historical external-port evidence | Revalidate all claims in this repository/current environment; keep dirty external trees untouched. |

**Decision checkpoints:** approve exact Smithay pin and patch strategy; initial required Wayland protocol/parity matrix; capture security policy; visual comparison tolerances; measured performance budgets. Record each decision with evidence before its dependent gate.
