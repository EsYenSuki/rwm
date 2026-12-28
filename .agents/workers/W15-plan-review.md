# W15 — Independent non-OpenAI Phase 2 plan review

Model: `local/PSU-LLM2/psu-qwen`; session `ses_d432344a3ffeUUvSutD4Y5EYhK`; read-only.
Scope: review `.agents/PHASE2_PLAN.md` and `.agents/CONTRACTS.md` against user requirements and Phase 1/2 evidence.

## Verdict

approve-with-changes.

## Must-fix findings and integration

1. Missing dedicated `effects`/backdrop graph ownership → added `render::effects` ownership to plan §2/§3 and CONTRACTS (§Ownership/render), covering Phase 3 seam and Phase 5 backdrop graph, shaders, damage expansion, visual harnesses.
2. Damage expansion under-specified → added damage-expansion contract in plan §2/§3 and CONTRACTS: blur-size expansion including `ceil(strength*3.6)` + configured noise radius, buffer-age diffing, full damage on glass parameter changes; scale/priority noted for Phase 5.
3. Two-clock ambiguity for animation vs 16 ms bar cadence → plan §3.1 and CONTRACTS now specify one injectable monotonic clock owned by shared app/state driving both (production `Instant`, controllable in tests).
4. No named owner/task for X11 compatibility regression fixtures → plan §3.0 and CONTRACTS require named fixture owner/task before extraction covering WM_CLASS selectors, dock-trigger WM_NAME-only mismatch, absence of own-window EWMH type/strut/skip, center-class switching race check, text metrics/window identities.
5. Gate 5 lacked explicit rule-fold parity and precision comparison → plan §4 Phase 5/Gate 5 and CONTRACTS add all-matching fold vs first-match-wins parity, first-set animation selection, cubic-bezier solver parity, and low-precision vs reference glass-pass numeric comparison before Gate 5.

## Additional fixes integrated

- Corrected reviewer typo: authoritative transition curve is `(0.5,0.0,0.5,1.0)` over 200 ms (`picom.conf:91–93`, `PICOM_COMPATIBILITY.md`), not `(0.5,0,0,1.0)`.
- Gate 4 adds per-output damage-tracker test: independently damage two outputs with differing client sizes, verify no cross-output damage bleed.
- Gate 5 requires unverified Picom items (saved-image-blend geometry change, animation-frame damage, workspace fly-out, XDamage interaction) resolved with reference evidence or explicitly scoped out by recorded decision; otherwise Gate 5 blocks.
- Risks table adds effects-damage vs scanout/geometry-change animation/saved-image-blend items and predeclared tolerances.

## Positive checks confirmed

Non-OpenAI enforcement, never merge main, separate branches/worktrees, Smithay 0.7.x + calloop justified, native resource isolation, platform boundary contracts, Picom audit depth (strength 6 = iterations 3/offset 2.50/expand 49, liquid-glass math/FBO/damage/transitions), headless Xvfb baseline 260 pass/1 ignored realistic, untestable hardware gates block rather than waive, strict Phase 3→4→5→6 sequencing.
