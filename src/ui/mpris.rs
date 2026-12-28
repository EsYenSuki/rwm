//! Shared MPRIS expanded panel layout and hit regions.
//!
//! The X11 bar adapter paints the panel and routes pointer/button events
//! through these same geometry values, so a future native backend gets the
//! identical control placement without copying hardcoded offsets.

use crate::services::mpris::volume_position;

pub const MPRIS_WIDTH: i32 = 240;
pub const MPRIS_CONTROL_W: i32 = 34;
pub const MPRIS_SCROLL_PAD: i32 = 8;

/// Horizontal slider/control spacing used by the expanded panel.
const SLIDER_LEFT: i32 = MPRIS_CONTROL_W + 12;
const SLIDER_RIGHT_RESERVE: i32 = 120;
const SLIDER_TRACK_GAP: i32 = 6;
const VOLUME_LABEL_W: i32 = 46;
const PLAYBACK_X: i32 = 10;
const CONTROL_TEXT_W: i32 = 28;
const VOLUME_TEXT_W: i32 = 38;
const DRAG_X_OFFSET: i32 = 12;

/// The MPRIS panel's volume slider in a bar `w` wide: `(x, width)`.
pub fn slider_span(w: i32) -> (i32, i32) {
    (SLIDER_LEFT, (w - SLIDER_LEFT - SLIDER_RIGHT_RESERVE).max(1))
}

/// The MPRIS panel's volume knob in a bar `w` wide, as `(x, y, width, height)`
/// relative to the panel. The window manager places the marker window here.
pub fn knob(w: i32, bh: i32, volume: f32, marker_hovered: bool) -> (i32, i32, i32, i32) {
    let (slider_x, slider_w) = slider_span(w);
    let track_y = bh + bh / 2 - 2;
    let fill_w = (slider_w as f32 * volume_position(volume)).round() as i32;
    let knob_w = if marker_hovered { 32 } else { 24 };
    let knob_h = if marker_hovered { 20 } else { 16 };
    let mut knob_x = (slider_x + fill_w).clamp(slider_x, slider_x + slider_w);
    if marker_hovered {
        knob_x -= (32 - 24) / 2;
    }
    let knob_y = track_y + 2 - knob_h / 2;
    (knob_x, knob_y, knob_w, knob_h)
}

/// Resolved positions for one expanded panel frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MprisPanelLayout {
    pub panel_width: i32,
    pub bar_height: i32,
    pub control_w: i32,
    pub slider_x: i32,
    pub slider_w: i32,
    pub volume_x: i32,
    pub previous_x: i32,
    pub next_x: i32,
    pub playback_x: i32,
    pub control_text_w: i32,
    pub volume_text_w: i32,
    pub control_y: i32,
    pub control_h: i32,
    pub track_y: i32,
    pub track_h: i32,
    pub fill_w: i32,
    pub knob_w: i32,
    /// Half-width of the draggable hover region around the slider.
    pub marker_half: i32,
}

/// Where a click inside the expanded panel landed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MprisHit {
    PlayPause,
    Volume,
    Previous,
    Next,
    None,
}

impl MprisPanelLayout {
    pub fn compute(panel_width: i32, bar_height: i32, volume: f32, marker_hovered: bool) -> Self {
        let (slider_x, slider_w) = slider_span(panel_width);
        let volume_x = slider_x + slider_w + SLIDER_TRACK_GAP;
        let previous_x = volume_x + VOLUME_LABEL_W;
        let next_x = previous_x + MPRIS_CONTROL_W;
        let control_y = bar_height + 4;
        let control_h = (bar_height - 8).max(1);
        let track_y = bar_height + bar_height / 2 - 2;
        let fill_w = (slider_w as f32 * volume_position(volume)).round() as i32;
        let knob_w = knob(panel_width, bar_height, volume, marker_hovered).2;
        let marker_half = if marker_hovered { 16 } else { 12 };
        Self {
            panel_width,
            bar_height,
            control_w: MPRIS_CONTROL_W,
            slider_x,
            slider_w,
            volume_x,
            previous_x,
            next_x,
            playback_x: PLAYBACK_X,
            control_text_w: CONTROL_TEXT_W,
            volume_text_w: VOLUME_TEXT_W,
            control_y,
            control_h,
            track_y,
            track_h: 4,
            fill_w,
            knob_w,
            marker_half,
        }
    }

    /// Slider position from a pointer x relative to the panel, preserving the
    /// legacy 12-pixel drag offset.
    pub fn slider_position_from_x(&self, x: i32) -> f32 {
        (x - self.slider_x - DRAG_X_OFFSET) as f32 / self.slider_w as f32
    }

    /// Exact click classification used by the expanded panel's input handler.
    pub fn hit(&self, x: i32) -> MprisHit {
        if x < self.control_w {
            MprisHit::PlayPause
        } else if x >= self.slider_x - self.marker_half
            && x <= self.slider_x + self.slider_w + self.marker_half
        {
            MprisHit::Volume
        } else if x >= self.previous_x && x < self.next_x {
            MprisHit::Previous
        } else if x >= self.next_x && x < self.next_x + self.control_w {
            MprisHit::Next
        } else {
            MprisHit::None
        }
    }

    /// Whether `x` (relative to the panel's left edge) is on a transport
    /// button. The slider is not included, matching the legacy collapsed-bar
    /// click routing predicate.
    pub fn transport_hit(&self, x: i32) -> bool {
        x < self.control_w
            || (x >= self.previous_x && x < self.next_x)
            || (x >= self.next_x && x < self.next_x + self.control_w)
    }
}

/// Convenience predicate used by the shared bar hit-region API.
pub fn transport_hit(panel_width: i32, x: i32) -> bool {
    MprisPanelLayout::compute(panel_width, 0, 0.0, false).transport_hit(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_offsets_match_legacy_panel() {
        let l = MprisPanelLayout::compute(320, 35, 0.5, false);
        assert_eq!((l.slider_x, l.slider_w), (46, 154));
        assert_eq!(l.volume_x, 206);
        assert_eq!(l.previous_x, 252);
        assert_eq!(l.next_x, 286);
        assert_eq!(l.control_y, 39);
        assert_eq!(l.control_h, 27);
        assert_eq!(l.track_y, 50);
        assert_eq!(l.fill_w, (154.0f32 * volume_position(0.5)).round() as i32);
        assert_eq!(l.knob_w, 24);
        assert_eq!(l.marker_half, 12);
    }

    #[test]
    fn hit_regions_match_legacy_button_routing() {
        let l = MprisPanelLayout::compute(320, 35, 0.5, false);
        assert_eq!(l.hit(0), MprisHit::PlayPause);
        assert_eq!(l.hit(33), MprisHit::PlayPause);
        assert_eq!(l.hit(34), MprisHit::None);
        // Slider span plus marker half (12).
        assert_eq!(l.hit(46 - 12), MprisHit::Volume);
        assert_eq!(l.hit(46 - 13), MprisHit::None);
        assert_eq!(l.hit(46 + 154 + 12), MprisHit::Volume);
        assert_eq!(l.hit(46 + 154 + 13), MprisHit::None);
        assert_eq!(l.hit(251), MprisHit::None);
        assert_eq!(l.hit(252), MprisHit::Previous);
        assert_eq!(l.hit(285), MprisHit::Previous);
        assert_eq!(l.hit(286), MprisHit::Next);
        assert_eq!(l.hit(319), MprisHit::Next);
        assert_eq!(l.hit(320), MprisHit::None);
    }

    #[test]
    fn transport_hit_excludes_slider() {
        let l = MprisPanelLayout::compute(320, 35, 0.5, false);
        assert!(l.transport_hit(0));
        assert!(l.transport_hit(33));
        assert!(!l.transport_hit(46));
        assert!(!l.transport_hit(200));
        assert!(l.transport_hit(252));
        assert!(l.transport_hit(319));
        assert!(!l.transport_hit(320));
    }

    #[test]
    fn slider_drag_preserves_legacy_offset() {
        let l = MprisPanelLayout::compute(320, 35, 0.5, false);
        assert_eq!(l.slider_position_from_x(46 + 12), 0.0);
        assert_eq!(l.slider_position_from_x(46 + 12 + 154), 1.0);
    }

    #[test]
    fn hovered_knob_widens_drag_region() {
        let l = MprisPanelLayout::compute(320, 35, 0.5, true);
        assert_eq!(l.knob_w, 32);
        assert_eq!(l.marker_half, 16);
        assert_eq!(l.hit(46 - 16), MprisHit::Volume);
        assert_eq!(l.hit(46 - 17), MprisHit::None);
    }
}
