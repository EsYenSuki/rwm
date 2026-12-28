//! Shared volume/brightness OSD layout and raster pixel helpers.
//!
//! All geometry and pixel math is backend-neutral; the X11 adapter only uploads
//! the returned ARGB pixels and copies text through its measurement/drawing
//! primitives.

use crate::render::text::TextMeasure;
use crate::ui::shape::rounded_coverage;

pub const OSD_BG: u32 = 0x2E383F;
pub const OSD_FG: u32 = 0xB8FFC5;

/// Target pill width for a given bar height.
pub fn target_width(bar_height: i32) -> i32 {
    (bar_height * 6).clamp(180, 240)
}

/// Blended RGBA color of the track (half-opacity green over the dark pill).
pub fn track_color() -> [f32; 4] {
    [
        0x87 as f32 / 255.0 * 0.5 + 0x2E as f32 / 255.0 * 0.5,
        0xC2 as f32 / 255.0 * 0.5 + 0x38 as f32 / 255.0 * 0.5,
        0x91 as f32 / 255.0 * 0.5 + 0x3F as f32 / 255.0 * 0.5,
        1.0,
    ]
}

/// Resolved geometry for one OSD frame.
#[derive(Clone, Debug, PartialEq)]
pub struct OsdLayout {
    pub outer_radius: i32,
    pub icon_size: i32,
    pub icon_x: i32,
    pub icon_y: i32,
    pub percent_text: String,
    pub percent_slot: i32,
    pub percent_x: i32,
    pub percent_y: i32,
    pub pad: i32,
    pub track_x: i32,
    pub track_y: i32,
    pub track_w: i32,
    pub track_h: i32,
    pub radius: i32,
    pub fill_w: i32,
}

/// Compute the OSD layout using the shared `TextMeasure` contract.
pub fn layout(
    m: &dyn TextMeasure,
    width: i32,
    height: i32,
    value: i32,
    fill_pct: f32,
) -> OsdLayout {
    let value = value.max(0);
    let fill_pct = fill_pct.clamp(0.0, 100.0);
    let outer_radius = height / 2;
    let icon_size = ((height as f32 * 0.42).round() as i32).max(1);
    let percent_text = format!("{value}%");
    // Reserve "100%" width so the track stays the same size at every value.
    let percent_slot = m.text_width("100%");
    // Inner gaps use `pad`; the two outer edges use twice that, so the icon
    // and percentage sit a little further inside the pill.
    let pad = (height / 8).max(4);
    let edge = 2 * pad;
    let icon_x = edge;
    let track_x = icon_x + icon_size + pad;
    let track_w = (width - icon_size - percent_slot - 6 * pad).max(1);
    let track_h = ((height as f32 * 0.48).round() as i32).max(1);
    let track_y = (height - track_h) / 2;
    let radius = track_h / 2;
    // Right-align the number inside the fixed slot so "5%" and "100%" do not
    // make the label look like it shifts the layout.
    let percent_x =
        track_x + track_w + pad + (percent_slot - m.text_width(&percent_text));
    let fill_w = ((track_w as f32) * (fill_pct / 100.0)).round() as i32;
    let icon_y = (height - icon_size) / 2;
    OsdLayout {
        outer_radius,
        icon_size,
        icon_x,
        icon_y,
        percent_text,
        percent_slot,
        percent_x,
        percent_y: track_y,
        pad,
        track_x,
        track_y,
        track_w,
        track_h,
        radius,
        fill_w,
    }
}

pub fn pack_pixel(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let r = (r as u32 * a as u32 / 255) << 16;
    let g = (g as u32 * a as u32 / 255) << 8;
    let b = b as u32 * a as u32 / 255;
    (a as u32) << 24 | r | g | b
}

/// Rounded fill with the SVG's horizontal `#B8FFC5` to `#87B990` gradient.
pub fn fill_pixels(w: u32, h: u32, radius: f32) -> Vec<u32> {
    let mut pixels = vec![0u32; (w * h) as usize];
    let span = (w - 1).max(1) as f32;
    for py in 0..h {
        for px in 0..w {
            let cov = rounded_coverage(
                px as f64,
                py as f64,
                w as f64,
                h as f64,
                radius as f64,
            );
            if cov <= 0.0 {
                continue;
            }
            let t = px as f32 / span;
            let r = (184.0 + (135.0 - 184.0) * t).round() as u8;
            let g = (255.0 + (185.0 - 255.0) * t).round() as u8;
            let b = (197.0 + (144.0 - 197.0) * t).round() as u8;
            let a = (cov * 255.0).round() as u8;
            pixels[(py * w + px) as usize] = pack_pixel(r, g, b, a);
        }
    }
    pixels
}

pub(crate) fn point_in_poly(x: f32, y: f32, pts: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Analytic coverage for the two vector icons. Coordinates are normalized to a
/// square so brightness and every volume level share one exact size.
pub fn icon_hit(brightness: bool, value: i32, muted: bool, x: f32, y: f32) -> bool {
    if brightness {
        let dx = x - 0.5;
        let dy = y - 0.5;
        let d = (dx * dx + dy * dy).sqrt();
        if (d - 0.22).abs() < 0.035 {
            return true;
        }
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::PI / 4.0;
            let ux = a.cos();
            let uy = a.sin();
            let along = dx * ux + dy * uy;
            let across = (-dx * uy + dy * ux).abs();
            if along >= 0.34 && along <= 0.48 && across < 0.035 {
                return true;
            }
        }
        return false;
    }

    // Speaker body, matching the reference polygon.
    const SPEAKER: [(f32, f32); 6] = [
        (0.70, 0.10),
        (0.50, 0.30),
        (0.16, 0.30),
        (0.16, 0.70),
        (0.50, 0.70),
        (0.70, 0.90),
    ];
    if point_in_poly(x, y, &SPEAKER) {
        return true;
    }
    if muted || value == 0 {
        let u = x - 0.84;
        let v = y - 0.5;
        return u.abs() < 0.13
            && v.abs() < 0.13
            && ((u - v).abs() < 0.035 || (u + v).abs() < 0.035);
    }
    let dx = x - 0.70;
    let dy = y - 0.5;
    let d = (dx * dx + dy * dy).sqrt();
    let radii: &[f32] = if value < 20 {
        &[0.16]
    } else if value < 55 {
        &[0.28]
    } else {
        &[0.20, 0.34]
    };
    radii
        .iter()
        .any(|r| (d - r).abs() < 0.028 && dx > 0.0 && dy.abs() < dx * 1.2)
}

/// Rasterize one icon with 2x2 supersampling. The shape is fixed, so all
/// volume levels and brightness are exactly the same size.
pub fn icon_pixels(brightness: bool, value: i32, muted: bool, size: u32) -> Vec<u32> {
    let mut pixels = vec![0u32; (size * size) as usize];
    for py in 0..size {
        for px in 0..size {
            let mut hits = 0u32;
            for sy in 0..2 {
                for sx in 0..2 {
                    let x = (px as f32 + (sx as f32 + 0.5) / 2.0) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / 2.0) / size as f32;
                    if icon_hit(brightness, value, muted, x, y) {
                        hits += 1;
                    }
                }
            }
            if hits != 0 {
                let a = (hits * 255 / 4) as u8;
                pixels[(py * size + px) as usize] = pack_pixel(0xB8, 0xFF, 0xC5, a);
            }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedMetrics;

    #[test]
    fn target_width_matches_legacy_clamp() {
        assert_eq!(target_width(35), 210);
        assert_eq!(target_width(20), 180);
        assert_eq!(target_width(50), 240);
    }

    #[test]
    fn layout_matches_legacy_equations() {
        let m = FixedMetrics::new(10, 19, 19);
        let l = layout(&m, 210, 35, 50, 62.5);
        assert_eq!(l.outer_radius, 17);
        // icon_size = round(35 * 0.42) = 15; pad = max(4, 4) = 4
        assert_eq!(l.icon_size, 15);
        assert_eq!(l.pad, 4);
        assert_eq!(l.icon_x, 8);
        assert_eq!(l.icon_y, 10);
        let percent_slot = m.text_width("100%");
        assert_eq!(l.percent_slot, percent_slot);
        assert_eq!(l.track_x, 8 + 15 + 4);
        assert_eq!(l.track_w, (210 - 15 - percent_slot - 24).max(1));
        assert_eq!(l.track_h, ((35.0f32 * 0.48).round() as i32).max(1));
        assert_eq!(l.track_y, (35 - l.track_h) / 2);
        assert_eq!(l.radius, l.track_h / 2);
        assert_eq!(l.percent_text, "50%");
        assert_eq!(
            l.percent_x,
            l.track_x + l.track_w + l.pad + (percent_slot - m.text_width("50%"))
        );
        assert_eq!(
            l.fill_w,
            ((l.track_w as f32) * 0.625).round() as i32
        );
    }

    #[test]
    fn fill_pixels_are_clipped_to_rounded_bounds() {
        let px = fill_pixels(20, 10, 4.0);
        assert_eq!(px.len(), 200);
        // Center is opaque; corners are transparent.
        assert_eq!(px[5 * 20 + 10] >> 24, 255);
        assert_eq!(px[0] >> 24, 0);
        assert_eq!(px[199] >> 24, 0);
    }

    #[test]
    fn icon_pixels_are_nonempty_for_volume_and_brightness() {
        let b = icon_pixels(true, 50, false, 15);
        assert!(b.iter().any(|&p| p >> 24 > 0));
        let v = icon_pixels(false, 75, false, 15);
        assert!(v.iter().any(|&p| p >> 24 > 0));
        let muted = icon_pixels(false, 50, true, 15);
        assert!(muted.iter().any(|&p| p >> 24 > 0));
    }
}
