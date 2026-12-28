//! Shared clock contract: text formatting, roll easing, and geometry/chrome.
//!
//! All backends display the same minute-granularity clock and animate text
//! changes with the same cubic ease-out. Backends own their drawable/cache
//! resources, but take layout and chrome commands from here.

use std::time::Duration;

use crate::bar::{scheme_title, BORDERPX, CLOCKPAD, CLRBORDER, VERTPADBAR};
use crate::render::commands::{Color, Command};
use crate::render::text::TextMeasure;
use crate::tree::Rect;
use crate::ui::anim::ease_out_cubic;

/// Format the displayed clock string from local wall-clock components.
pub fn format_clock(hour: i32, minute: i32) -> String {
    format!("{hour:02}:{minute:02}")
}

/// Progress `0..=1` of the clock text roll at `elapsed` into `duration`.
pub fn roll_progress(elapsed: Duration, duration: Duration) -> f32 {
    if duration.is_zero() {
        return 1.0;
    }
    let t = (elapsed.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0);
    ease_out_cubic(t)
}

/// Roll opacity frame `0..=255` derived from [`roll_progress`].
pub fn roll_frame(progress: f32) -> u32 {
    (progress.clamp(0.0, 1.0) * 255.0).round() as u32
}

/// Geometry of the fixed clock text inside a bar/clock window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockTextBox {
    pub x: i32,
    pub ty: i32,
    pub th: i32,
    pub tcw: i32,
    pub lpad: i32,
}

/// Compute the centered fixed-text clock box for a window `w` wide.
pub fn text_box(m: &dyn TextMeasure, w: i32, bh: i32, text: &str) -> ClockTextBox {
    let tcw = m.text_width(text) + 2 * CLOCKPAD;
    let x = ((w - tcw) / 2).max(0);
    ClockTextBox {
        x,
        ty: BORDERPX + VERTPADBAR / 2,
        th: bh - VERTPADBAR,
        tcw,
        lpad: CLOCKPAD,
    }
}

/// Chrome commands for the opaque fixed-text clock fallback (no ARGB visual).
/// The text itself is painted by the backend's cached text path at
/// [`text_box`], preserving Xft metrics and the opaque-text picture cache.
pub fn opaque_text_chrome_commands(
    w: i32,
    bh: i32,
    edge_left: bool,
    edge_right: bool,
) -> Vec<Command> {
    let mut cmds = Vec::new();
    if w <= 0 || bh <= 0 {
        return cmds;
    }
    let scheme = scheme_title();
    cmds.push(Command::FillRect {
        rect: Rect {
            x: 0,
            y: 0,
            w: w as u32,
            h: bh as u32,
        },
        color: Color::from_hex(CLRBORDER),
    });
    let bh_n = bh - BORDERPX * 2;
    if bh_n > 0 {
        cmds.push(Command::FillRect {
            rect: Rect {
                x: 0,
                y: BORDERPX,
                w: w as u32,
                h: bh_n as u32,
            },
            color: Color::from_rgba(scheme.bg),
        });
    }
    if !edge_left && BORDERPX > 0 {
        cmds.push(Command::FillRect {
            rect: Rect {
                x: 0,
                y: 0,
                w: BORDERPX as u32,
                h: bh as u32,
            },
            color: Color::from_rgba(scheme.bg),
        });
    }
    if !edge_right && w - BORDERPX > 0 {
        cmds.push(Command::FillRect {
            rect: Rect {
                x: w - BORDERPX,
                y: 0,
                w: BORDERPX as u32,
                h: bh as u32,
            },
            color: Color::from_rgba(scheme.bg),
        });
    }
    cmds
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedMetrics;

    #[test]
    fn clock_format_is_zero_padded_24_hour() {
        assert_eq!(format_clock(0, 0), "00:00");
        assert_eq!(format_clock(9, 5), "09:05");
        assert_eq!(format_clock(23, 59), "23:59");
    }

    #[test]
    fn roll_progress_uses_injectable_durations() {
        let d = Duration::from_millis(180);
        assert_eq!(roll_progress(Duration::ZERO, d), 0.0);
        assert_eq!(roll_progress(d, d), 1.0);
        assert_eq!(roll_progress(Duration::from_millis(500), d), 1.0);
        let mid = roll_progress(Duration::from_millis(90), d);
        // Eased curve is past halfway at the temporal midpoint.
        assert!(mid > 0.5 && mid < 1.0);
        assert_eq!(roll_frame(roll_progress(Duration::ZERO, d)), 0);
        assert_eq!(roll_frame(roll_progress(d, d)), 255);
        // Zero duration completes immediately.
        assert_eq!(roll_progress(Duration::ZERO, Duration::ZERO), 1.0);
    }

    #[test]
    fn text_box_centers_and_clamps_like_legacy_clock() {
        let m = FixedMetrics::new(10, 19, 19);
        let clock = "12:34";
        let box_ = text_box(&m, 200, 35, clock);
        let tcw = m.text_width(clock) + 2 * CLOCKPAD;
        assert_eq!(box_.tcw, tcw);
        assert_eq!(box_.x, ((200 - tcw) / 2).max(0));
        assert_eq!(box_.ty, BORDERPX + VERTPADBAR / 2);
        assert_eq!(box_.th, 35 - VERTPADBAR);
        assert_eq!(box_.lpad, CLOCKPAD);
        let narrow = text_box(&m, 10, 35, clock);
        assert_eq!(narrow.x, 0);
    }

    #[test]
    fn opaque_clock_chrome_matches_legacy_rects() {
        let cmds = opaque_text_chrome_commands(120, 35, true, true);
        assert_eq!(cmds.len(), 2);
        assert!(matches!(
            cmds[0],
            Command::FillRect {
                rect: Rect { x: 0, y: 0, w: 120, h: 35 },
                ..
            }
        ));
        assert!(matches!(
            cmds[1],
            Command::FillRect {
                rect: Rect { x: 0, y: 2, w: 120, h: 31 },
                ..
            }
        ));
        let edges = opaque_text_chrome_commands(120, 35, false, false);
        assert_eq!(edges.len(), 4);
        assert!(edges.iter().any(|c| matches!(
            c,
            Command::FillRect {
                rect: Rect { x: 0, y: 0, w: 2, h: 35 },
                ..
            }
        )));
        assert!(edges.iter().any(|c| matches!(
            c,
            Command::FillRect {
                rect: Rect { x: 118, y: 0, w: 2, h: 35 },
                ..
            }
        )));
        // One-sided edge coverage only paints the requested divider.
        let left_only = opaque_text_chrome_commands(120, 35, false, true);
        assert_eq!(left_only.len(), 3);
        assert!(opaque_text_chrome_commands(0, 35, false, false).is_empty());
    }
}
