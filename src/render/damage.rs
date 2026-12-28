//! Shared per-output damage tracking primitives.
//!
//! Phase 3 provides the renderer-neutral region and expansion seam; X11 keeps
//! using its existing explicit redraw/damage paths and external Picom. The
//! expansion math for blur/glass is exercised in tests only and is wired into
//! the native compositor in Phases 4–5.

use crate::tree::Rect;

/// One or more damaged rectangles within an output's logical coordinate space.
///
/// A `DamageRegion` is intentionally simple: adapters merge/expand as needed.
/// It tracks whether a full-output repaint was requested, which is how a
/// change that invalidates cached backdrop content is represented.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DamageRegion {
    pub full: bool,
    pub rects: Vec<Rect>,
}

impl DamageRegion {
    pub fn new() -> DamageRegion {
        DamageRegion::default()
    }

    pub fn is_empty(&self) -> bool {
        !self.full && self.rects.is_empty()
    }

    pub fn clear(&mut self) {
        self.full = false;
        self.rects.clear();
    }

    pub fn add(&mut self, rect: Rect) {
        if self.full || rect.w == 0 || rect.h == 0 {
            return;
        }
        self.rects.push(rect);
    }

    /// Marks the whole output dirty; individual rectangles are discarded.
    pub fn force_full(&mut self, output: Rect) {
        self.full = true;
        self.rects.clear();
        let _ = output;
    }

    /// Expands every tracked rectangle by `padding` pixels on every side,
    /// clamped to the output bounds when provided.
    pub fn expand(&self, padding: i32, bounds: Option<Rect>) -> DamageRegion {
        if self.full {
            return self.clone();
        }
        let p = padding.max(0);
        let mut out = DamageRegion::new();
        let mut rects = Vec::with_capacity(self.rects.len());
        for r in &self.rects {
            let x0 = r.x.saturating_sub(p);
            let y0 = r.y.saturating_sub(p);
            let x1 = (r.x as i64 + r.w as i64 + p as i64).min(i32::MAX as i64) as i32;
            let y1 = (r.y as i64 + r.h as i64 + p as i64).min(i32::MAX as i64) as i32;
            let expanded = Rect {
                x: x0,
                y: y0,
                w: (x1 - x0).max(0) as u32,
                h: (y1 - y0).max(0) as u32,
            };
            if let Some(b) = bounds {
                let ix0 = expanded.x.max(b.x);
                let iy0 = expanded.y.max(b.y);
                let ix1 = (expanded.x as i64 + expanded.w as i64)
                    .min(b.x as i64 + b.w as i64) as i32;
                let iy1 = (expanded.y as i64 + expanded.h as i64)
                    .min(b.y as i64 + b.h as i64) as i32;
                if ix1 > ix0 && iy1 > iy0 {
                    rects.push(Rect {
                        x: ix0,
                        y: iy0,
                        w: (ix1 - ix0) as u32,
                        h: (iy1 - iy0) as u32,
                    });
                }
            } else {
                rects.push(expanded);
            }
        }
        out.rects = rects;
        out
    }

    /// Union of all tracked rectangles when not full, or the output rect when
    /// full. Useful for conservative backend damage submission.
    pub fn bounding_rect(&self, output: Rect) -> Option<Rect> {
        if self.full {
            return Some(output);
        }
        let mut iter = self.rects.iter();
        let first = *iter.next()?;
        let mut x0 = first.x as i64;
        let mut y0 = first.y as i64;
        let mut x1 = first.x as i64 + first.w as i64;
        let mut y1 = first.y as i64 + first.h as i64;
        for r in iter {
            x0 = x0.min(r.x as i64);
            y0 = y0.min(r.y as i64);
            x1 = x1.max(r.x as i64 + r.w as i64);
            y1 = y1.max(r.y as i64 + r.h as i64);
        }
        Some(Rect {
            x: x0 as i32,
            y: y0 as i32,
            w: (x1 - x0).max(0) as u32,
            h: (y1 - y0).max(0) as u32,
        })
    }
}

/// Expansion parameters for a damaged rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DamageExpansion {
    /// Picom-equivalent glass edge displacement `ceil(strength * 3.6)`.
    pub glass_edge: i32,
    /// Sampling noise radius (`liquid-glass-noise-radius` in pixels).
    pub noise_radius: f32,
    /// Additional kernel/backdrop radius (resolved with the Phase 5 blur
    /// implementation, e.g. dual-kawase's precomputed expansion).
    pub extra: i32,
}

impl DamageExpansion {
    pub fn new(glass_edge: i32, noise_radius: f32, extra: i32) -> Self {
        Self {
            glass_edge: glass_edge.max(0),
            noise_radius: noise_radius.max(0.0),
            extra: extra.max(0),
        }
    }

    /// Total integer padding applied to damage rectangles.
    ///
    /// Verified Picom source (`gl/blur.c` `gl_create_blur_context`) resizes the
    /// intermediate region by `max(blur_expand, ceil(strength*3.6),
    /// noise_radius)`, not the sum of those terms.
    pub fn total_padding(&self) -> i32 {
        let noise = self.noise_radius.ceil().max(0.0) as i32;
        self.extra.max(self.glass_edge).max(noise).max(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn damage_add_and_clear() {
        let mut d = DamageRegion::new();
        assert!(d.is_empty());
        d.add(r(10, 10, 5, 5));
        d.add(r(0, 0, 0, 0));
        assert!(!d.is_empty());
        assert_eq!(d.rects.len(), 1);
        assert_eq!(d.bounding_rect(r(0, 0, 100, 100)), Some(r(10, 10, 5, 5)));
        d.clear();
        assert!(d.is_empty());
        assert_eq!(d.bounding_rect(r(0, 0, 100, 100)), None);
    }

    #[test]
    fn expand_clamps_to_output_and_handles_edges() {
        let mut d = DamageRegion::new();
        d.add(r(2, 2, 10, 10));
        d.add(r(95, 95, 10, 10));
        let bounded = d.expand(5, Some(r(0, 0, 100, 100)));
        assert_eq!(bounded.rects[0], r(0, 0, 17, 17));
        assert_eq!(bounded.rects[1], r(90, 90, 10, 10));
        let unbounded = d.expand(5, None);
        assert_eq!(unbounded.rects[0], r(-3, -3, 20, 20));
    }

    #[test]
    fn full_damage_short_circuits() {
        let mut d = DamageRegion::new();
        d.add(r(1, 1, 2, 2));
        d.force_full(r(0, 0, 100, 100));
        assert!(d.full);
        assert!(d.rects.is_empty());
        assert_eq!(d.expand(50, None).full, true);
        assert_eq!(d.bounding_rect(r(0, 0, 100, 100)), Some(r(0, 0, 100, 100)));
    }

    #[test]
    fn damage_expansion_matches_picom_max_formula() {
        // strength 6 => ceil(21.6) = 22, noise radius 3.5 => ceil 4, extra 0;
        // Picom takes the maximum of the expansion terms (blur.c:1507-1513).
        let e = DamageExpansion::new((6.0f32 * 3.6).ceil() as i32, 3.5, 0);
        assert_eq!(e.glass_edge, 22);
        assert_eq!(e.total_padding(), 22);
        let mut d = DamageRegion::new();
        d.add(r(20, 20, 10, 10));
        let expanded = d.expand(e.total_padding(), None);
        assert_eq!(expanded.rects[0], r(-2, -2, 54, 54));
        // Noise radius can dominate the glass term.
        let e = DamageExpansion::new(22, 30.2, 0);
        assert_eq!(e.total_padding(), 31);
        // Method expansion (e.g. dual-kawase 49) can dominate both.
        let e = DamageExpansion::new(22, 0.0, 49);
        assert_eq!(e.total_padding(), 49);
    }
}
