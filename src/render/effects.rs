//! Renderer-neutral effect descriptions and ordering seam (Phase 3).
//!
//! Phase 3 does not implement backdrop/glass rendering and does not change
//! X11 appearance; external Picom remains responsible for X11 effects. This
//! module only defines the shared description types, ordering key, and the
//! damage-invalidation predicates that Phases 4–5 will consume. Values mirror
//! the verified facts in `.agents/PICOM_COMPATIBILITY.md`.

use crate::render::damage::DamageExpansion;
use crate::tree::Rect;

/// Stable opaque identifier for a rendered surface/backdrop target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SurfaceId(pub u64);

/// Blur algorithm bucket used by the effect graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlurMethod {
    DualKawase,
    Kernel,
    None,
}

/// Blur parameters for a single target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurSpec {
    pub method: BlurMethod,
    /// Picom `blur-strength` (dual-kawase maps this to iterations/offset).
    pub strength: f32,
    /// Optional noise radius in pixels.
    pub noise_radius: f32,
    /// Precomputed kernel expansion for the chosen method, if known.
    pub kernel_expansion: i32,
}

impl BlurSpec {
    /// Dual-kawase strength 6 verified fixture: iterations 3, offset 2.50,
    /// min_radius 32, expand 49 (`backend_common.c` table).
    pub const fn dual_kawase_strength_6() -> BlurSpec {
        BlurSpec {
            method: BlurMethod::DualKawase,
            strength: 6.0,
            noise_radius: 0.0,
            kernel_expansion: 49,
        }
    }

    /// Damage expansion for this blur: glass edge term plus noise radius plus
    /// any precomputed kernel expansion.
    pub fn damage_expansion(&self) -> DamageExpansion {
        DamageExpansion::new(
            (self.strength.max(0.0) * 3.6).ceil() as i32,
            self.noise_radius,
            self.kernel_expansion,
        )
    }
}

/// Cubic Bezier curve `(x1, y1, x2, y2)` in unit square coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubicBezier {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl CubicBezier {
    /// Authoritative transition curve from the verified Picom config.
    pub const TRANSITION: CubicBezier = CubicBezier {
        x1: 0.5,
        y1: 0.0,
        x2: 0.5,
        y2: 1.0,
    };
    /// Authoritative liquid-glass edge displacement curve.
    pub const GLASS: CubicBezier = CubicBezier {
        x1: 1.0,
        y1: 0.1,
        x2: 1.0,
        y2: 0.1,
    };
}

/// Normalized liquid-glass parameters for one target/frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidGlassParams {
    pub strength: f32,
    pub aberration: f32,
    pub distance: f32,
    pub zoom: f32,
    pub zoom_follow_mouse: bool,
    pub anchor: (f32, f32),
    /// Optional blur gradient descriptors (e.g. `((25,100),(100,25))`).
    pub blur_gradient: Option<((i32, i32), (i32, i32))>,
    pub saturation: f32,
    pub curve: CubicBezier,
}

impl LiquidGlassParams {
    /// Focused defaults from the authoritative config (strength 100,
    /// aberration 50, distance 80, zoom 0.95, saturation 1.5).
    pub const FOCUSED: LiquidGlassParams = LiquidGlassParams {
        strength: 100.0,
        aberration: 50.0,
        distance: 80.0,
        zoom: 0.95,
        zoom_follow_mouse: false,
        anchor: (0.5, 0.5),
        blur_gradient: None,
        saturation: 1.5,
        curve: CubicBezier::GLASS,
    };

    /// Unfocused defaults from the authoritative config (strength 60,
    /// aberration 25, distance 30, zoom 0.98, saturation 1.5).
    pub const UNFOCUSED: LiquidGlassParams = LiquidGlassParams {
        strength: 60.0,
        aberration: 25.0,
        distance: 30.0,
        zoom: 0.98,
        zoom_follow_mouse: false,
        anchor: (0.5, 0.5),
        blur_gradient: None,
        saturation: 1.5,
        curve: CubicBezier::GLASS,
    };

    /// Any change to these parameters forces full output damage in the
    /// verified Picom damage contract.
    pub fn forces_full_damage_from(&self, other: &LiquidGlassParams) -> bool {
        self.strength != other.strength
            || self.aberration != other.aberration
            || self.distance != other.distance
            || self.zoom != other.zoom
            || self.zoom_follow_mouse != other.zoom_follow_mouse
            || self.anchor != other.anchor
            || self.blur_gradient != other.blur_gradient
    }
}

/// Renderer-neutral effect kind.
#[derive(Clone, Debug, PartialEq)]
pub enum EffectKind {
    Shadow {
        radius: i32,
        offset_x: i32,
        offset_y: i32,
        opacity: f32,
    },
    Blur(BlurSpec),
    LiquidGlass(LiquidGlassParams),
    FrameOpacity(f32),
    CornerRadius(u32),
    Fade {
        opacity: f32,
        curve: CubicBezier,
        remaining_ms: u32,
    },
}

/// Ordering stage for an effect relative to the target's own content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EffectStage {
    /// Effects that sample the backdrop behind the target before drawing it.
    Backdrop = 0,
    /// Effects applied to the target's own content.
    Content = 1,
    /// Effects added around/behind the target bounds (e.g. shadow).
    Surround = 2,
}

/// One effect request in the ordered graph.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectDescription {
    pub target: SurfaceId,
    pub stage: EffectStage,
    /// Stable order within the stage (lower runs first).
    pub order: u32,
    /// Target bounds in logical coordinates.
    pub bounds: Rect,
    pub kind: EffectKind,
}

/// Ordered effect list for one output frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EffectGraph {
    pub effects: Vec<EffectDescription>,
}

impl EffectGraph {
    pub fn new() -> EffectGraph {
        EffectGraph::default()
    }

    pub fn push(&mut self, effect: EffectDescription) {
        self.effects.push(effect);
    }

    /// Orders descriptions by stage then stable `order`, preserving insertion
    /// order for ties.
    pub fn ordered(&self) -> Vec<&EffectDescription> {
        let mut refs: Vec<&EffectDescription> = self.effects.iter().collect();
        refs.sort_by_key(|e| (e.stage, e.order));
        refs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_kawase_strength_six_expansion() {
        let b = BlurSpec::dual_kawase_strength_6();
        let e = b.damage_expansion();
        assert_eq!(e.glass_edge, 22);
        assert_eq!(e.extra, 49);
        assert_eq!(e.total_padding(), 49);
    }

    #[test]
    fn glass_parameter_changes_force_full_damage() {
        let a = LiquidGlassParams::FOCUSED;
        let b = LiquidGlassParams::UNFOCUSED;
        assert!(a.forces_full_damage_from(&b));
        let mut c = a;
        c.saturation = 2.0;
        assert!(!a.forces_full_damage_from(&c));
        let mut d = a;
        d.anchor = (0.25, 0.25);
        assert!(a.forces_full_damage_from(&d));
        let mut g = a;
        g.blur_gradient = Some(((25, 100), (100, 25)));
        assert!(a.forces_full_damage_from(&g));
    }

    #[test]
    fn effect_graph_orders_by_stage_then_order() {
        let r = Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        };
        let mut g = EffectGraph::new();
        g.push(EffectDescription {
            target: SurfaceId(2),
            stage: EffectStage::Content,
            order: 1,
            bounds: r,
            kind: EffectKind::CornerRadius(18),
        });
        g.push(EffectDescription {
            target: SurfaceId(1),
            stage: EffectStage::Surround,
            order: 0,
            bounds: r,
            kind: EffectKind::Shadow {
                radius: 18,
                offset_x: -18,
                offset_y: -18,
                opacity: 0.5,
            },
        });
        g.push(EffectDescription {
            target: SurfaceId(1),
            stage: EffectStage::Backdrop,
            order: 5,
            bounds: r,
            kind: EffectKind::Blur(BlurSpec::dual_kawase_strength_6()),
        });
        let ordered = g.ordered();
        let stage_seq: Vec<EffectStage> = ordered.iter().map(|e| e.stage).collect();
        assert_eq!(
            stage_seq,
            vec![
                EffectStage::Backdrop,
                EffectStage::Content,
                EffectStage::Surround
            ]
        );
    }

    #[test]
    fn authoritative_curves_match_verified_config() {
        assert_eq!(
            CubicBezier::TRANSITION,
            CubicBezier {
                x1: 0.5,
                y1: 0.0,
                x2: 0.5,
                y2: 1.0
            }
        );
        assert_eq!(
            CubicBezier::GLASS,
            CubicBezier {
                x1: 1.0,
                y1: 0.1,
                x2: 1.0,
                y2: 0.1
            }
        );
    }

}
