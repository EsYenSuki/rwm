//! Shared easing and timing-function math used by X11 UI and future backends.
//!
//! These are pure scalar functions with no platform dependencies. Keeping one
//! implementation here prevents the bar, OSD, clock roll, clipboard and dock
//! from drifting apart in their animation curves.

/// Cubic ease-out: fast start, decelerating into the target.
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Smoothstep (3t² - 2t³), clamped to `[0, 1]`.
pub fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Evaluate the `y` of a CSS-style cubic-bezier timing function at time `x`.
/// The curve runs from (0,0) to (1,1) with control points (x1,y1),(x2,y2).
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let bezier = |t: f32, a: f32, b: f32| {
        let mt = 1.0 - t;
        3.0 * mt * mt * t * a + 3.0 * mt * t * t * b + t * t * t
    };
    // Bisection is plenty accurate here and cannot diverge like Newton can.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    let mut t = x;
    for _ in 0..24 {
        let bx = bezier(t, x1, x2);
        if (bx - x).abs() < 1e-4 {
            break;
        }
        if bx < x {
            lo = t;
        } else {
            hi = t;
        }
        t = (lo + hi) / 2.0;
    }
    bezier(t, y1, y2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_cubic_matches_endpoints_and_midpoint() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert_eq!(ease_out_cubic(0.5), 0.875);
        // Clamps outside the unit interval.
        assert_eq!(ease_out_cubic(-1.0), 0.0);
        assert_eq!(ease_out_cubic(2.0), 1.0);
    }

    #[test]
    fn smoothstep_matches_endpoints_and_midpoint() {
        assert_eq!(smoothstep(0.0), 0.0);
        assert_eq!(smoothstep(0.5), 0.5);
        assert_eq!(smoothstep(1.0), 1.0);
        assert_eq!(smoothstep(-0.5), 0.0);
        assert_eq!(smoothstep(1.5), 1.0);
    }

    #[test]
    fn cubic_bezier_preserves_dock_curve_contract() {
        let up = |x| cubic_bezier(0.0, 0.5, 0.5, 1.0, x);
        let down = |x| cubic_bezier(0.5, 0.0, 1.0, 0.5, x);
        assert_eq!(up(0.0), 0.0);
        assert_eq!(up(1.0), 1.0);
        assert_eq!(down(0.0), 0.0);
        assert_eq!(down(1.0), 1.0);
        assert!(up(0.5) > 0.5);
        assert!(down(0.5) < 0.5);
        // Monotonic across the curve.
        let mut prev = 0.0;
        for i in 1..=20 {
            let y = up(i as f32 / 20.0);
            assert!(y >= prev - 1e-5, "curve must stay monotonic: {prev} -> {y}");
            prev = y;
        }
    }
}
