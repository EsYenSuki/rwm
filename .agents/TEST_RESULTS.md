# Test results

## Phase 1 (this branch)

- No code changes, builds, or test runs performed in this Phase 1 discovery pass (user constraint: Phase 1 records only; no source changes/builds/tests).
- Static evidence collection only: read-only source inspection by W01–W09 and orchestrator spot-checks (`rg`/`sed`) for corrections; external repos read-only.
- `git diff --check` run before commit; final validation result recorded in commit summary (only `.agents/` added on `refactor/phase1-discovery`).
- No regression claim is made for current X11 baseline because nothing was built or executed.

## Prior documented evidence (from `/home/hi/llm-wiki`, not re-run in Phase 1)

- 2026-12-27 `cargo test --offline --quiet`: `288 passed, 0 failed, 1 ignored` after partial X11 policy parity trace; `cargo check` clean (`wiki/rwm/wayland-x11-policy-parity.md`; `raw/rwm/wayland-x11-policy-parity-2026-12-27.md`).
- 2026-12-27 prior Wayland reports (external dirs): `285 unit tests pass`; nested GTK popup/cursor/drag tests; fake SNI tray item registered; native DRM eDP-1/HDMI-A-1 startup runs (`wiki/rwm/wayland-compositor-completion.md` and linked raw notes). These refer to external work dirs, not this branch; not verified here.
- W08/W09 documented-vs-unverified distinctions: see `ARCHITECTURE.md` and `BLOCKERS.md` (multi-output on-screen, VT resume/hotplug, live DBusMenu refresh, game/Vulkan direct scanout, input-to-photon latency, effects mapping remain unverified).
- Phase 0 probe in `/home/hi/Projects/rwm-bk/docs/wayland-phase0.md` reported i915 capabilities and connectors (read-only source doc; not re-run).

## Strict gate

- X11 refactor validation (G2) is required before native Wayland/effects/optimization work; those gates remain blocked and no tests for them were started in Phase 1.
