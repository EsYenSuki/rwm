//! Shared raster coverage helpers (backend-neutral, pure scalar math).

/// Anti-aliased coverage of a rounded-square pixel at `(x, y)` inside a `w`×`h`
/// box with corner radius `r`. Coordinates are pixel indices; the sample is the
/// pixel centre. Returns `[0, 1]`.
pub(crate) fn rounded_coverage(x: f64, y: f64, w: f64, h: f64, r: f64) -> f64 {
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let radius = r.max(0.0).min(w / 2.0).min(h / 2.0);
    let hw = w / 2.0;
    let hh = h / 2.0;
    let qx = (x + 0.5 - hw).abs() - (hw - radius);
    let qy = (y + 0.5 - hh).abs() - (hh - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    let distance = outside + inside - radius;
    (0.5 - distance).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_coverage_covers_center_and_clips_corner() {
        assert_eq!(rounded_coverage(50.0, 50.0, 100.0, 100.0, 16.0), 1.0);
        assert_eq!(rounded_coverage(0.0, 0.0, 100.0, 100.0, 16.0), 0.0);
        assert_eq!(rounded_coverage(0.0, 0.0, 0.0, 10.0, 2.0), 0.0);
    }
}
