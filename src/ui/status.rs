//! Shared battery gauge raster math used by the status bar.
//!
//! Pure pixel generation with no platform handles; the X11 adapter caches the
//! resulting ARGB pixels in an XRender picture keyed by the same state inputs.

use crate::services::status::BatteryGauge;

/// Supersampling factor for the battery raster. The shapes are tiny, so 8×8
/// samples per pixel gives smooth edges at a negligible cost (and the result
/// is cached between state changes).
const BATTERY_AA: usize = 8;

/// Signed distance to a rounded rectangle: negative inside, zero on the edge.
pub(crate) fn rounded_rect_distance(x: f64, y: f64, cx: f64, cy: f64, hw: f64, hh: f64, r: f64) -> f64 {
    let qx = (x - cx).abs() - (hw - r);
    let qy = (y - cy).abs() - (hh - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// The terminal is the right half of a circle, with a 1-unit gap after the
/// rectangle: centre (46, 12.5), radius 5 in 51×25 space. It ends exactly at
/// the right edge of the gauge.
pub(crate) fn nub_inside(x: f64, y: f64) -> bool {
    x >= 46.0 && (x - 46.0).hypot(y - 12.5) <= 5.0
}

pub(crate) fn point_in_polygon(x: f64, y: f64, pts: &[(f64, f64)]) -> bool {
    let mut inside = false;
    for i in 0..pts.len() {
        let (x1, y1) = pts[i];
        let (x2, y2) = pts[(i + 1) % pts.len()];
        if (y1 > y) != (y2 > y) && x < (x2 - x1) * (y - y1) / (y2 - y1) + x1 {
            inside = !inside;
        }
    }
    inside
}

/// Rasterize the battery body, level, terminal and bolt into premultiplied
/// 0xAARRGGBB pixels. Coverage comes from supersampling, so corners and the
/// semicircular terminal are antialiased without any font glyphs.
pub fn battery_pixels(
    gauge: BatteryGauge,
    w: u32,
    h: u32,
    fg: [f32; 4],
    bg: [f32; 4],
    bolt_x: f64,
) -> Vec<u32> {
    let percent = gauge.percent.clamp(0, 100) as f64;
    let fill_x = 44.0 * percent / 100.0;
    let nub_alpha = 0.5 + 0.5 * percent / 100.0;
    let bolt = [
        (bolt_x + 5.5, 5.5),
        (bolt_x, 13.0),
        (bolt_x + 10.5, 13.0),
        (bolt_x + 3.5, 19.5),
    ];
    let inv_samples = 1.0 / (BATTERY_AA * BATTERY_AA) as f64;
    let mut pixels = Vec::with_capacity((w * h) as usize);

    for sy in 0..h {
        for sx in 0..w {
            let (mut body, mut fill, mut nub, mut bolt_hits) = (0usize, 0usize, 0usize, 0usize);
            for sub_y in 0..BATTERY_AA {
                let py = (sy as f64 + (sub_y as f64 + 0.5) / BATTERY_AA as f64) * 25.0 / h as f64;
                for sub_x in 0..BATTERY_AA {
                    let px =
                        (sx as f64 + (sub_x as f64 + 0.5) / BATTERY_AA as f64) * 51.0 / w as f64;
                    if rounded_rect_distance(px, py, 23.0, 12.5, 22.0, 12.5, 8.0) <= 0.0 {
                        body += 1;
                        if px <= fill_x {
                            fill += 1;
                        }
                    }
                    if nub_inside(px, py) {
                        nub += 1;
                    }
                    if gauge.charging && point_in_polygon(px, py, &bolt) {
                        bolt_hits += 1;
                    }
                }
            }
            // Layers share the fg color, so their alpha composes directly.
            let a_body = 0.5 * body as f64 * inv_samples;
            let a_fill = fill as f64 * inv_samples;
            let a_nub = nub_alpha * nub as f64 * inv_samples;
            let a_fg = 1.0 - (1.0 - a_fill) * (1.0 - a_body) * (1.0 - a_nub);
            let a_bolt = bolt_hits as f64 * inv_samples;
            let alpha = a_fg * (1.0 - a_bolt) + a_bolt;
            // Keep premultiplied channels: XRender's ARGB32 format expects them.
            let light = a_fg * (1.0 - a_bolt);
            let r = fg[0] as f64 * light + bg[0] as f64 * a_bolt;
            let g = fg[1] as f64 * light + bg[1] as f64 * a_bolt;
            let b = fg[2] as f64 * light + bg[2] as f64 * a_bolt;
            let byte = |v: f64| -> u32 { (v.clamp(0.0, 1.0) * 255.0).round() as u32 };
            pixels.push(byte(alpha) << 24 | byte(r) << 16 | byte(g) << 8 | byte(b));
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_pixels_are_premultiplied_and_responsive_to_charge() {
        let fg = [0.6, 0.8, 1.0, 1.0];
        let bg = [0.1, 0.1, 0.2, 1.0];
        let empty = battery_pixels(
            BatteryGauge {
                percent: 0,
                charging: false,
            },
            51,
            25,
            fg,
            bg,
            1.0,
        );
        let full = battery_pixels(
            BatteryGauge {
                percent: 100,
                charging: false,
            },
            51,
            25,
            fg,
            bg,
            1.0,
        );
        assert_eq!(empty.len(), 51 * 25);
        assert_eq!(full.len(), 51 * 25);
        assert_ne!(empty, full);
        let center = full[12 * 51 + 23];
        assert_eq!(center >> 24, 255);
        // Premultiplied channels never exceed alpha.
        for p in empty.iter().chain(full.iter()) {
            let a = p >> 24;
            assert!(p >> 16 & 0xff <= a);
            assert!(p >> 8 & 0xff <= a);
            assert!(p & 0xff <= a);
        }
        let charged = battery_pixels(
            BatteryGauge {
                percent: 100,
                charging: true,
            },
            51,
            25,
            fg,
            bg,
            1.0,
        );
        assert_ne!(charged, full);
    }
}
