//! Shared text measurement contract.
//!
//! Layout (bar model, hit regions) and rendering (glyph runs) must consume the
//! same measurements. Backends implement this trait with their font service
//! (Xft today, fontdue/cosmic-text or equivalent later). Implementations are
//! expected to cache by font/scale/text; the trait uses `&self` to match the
//! existing interior-mutable Xft `Metrics` cache.

/// Measured extent of a text run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextExtent {
    /// Advance width in logical pixels.
    pub width: i32,
    /// Font height (ascent + descent).
    pub height: i32,
    /// Baseline offset from the top of the glyph box.
    pub ascent: i32,
    /// Horizontal padding applied on each side (`lrpad`).
    pub lrpad: i32,
}

impl TextExtent {
    /// Advance plus left/right padding, as used by bar section widths.
    pub fn total_width(&self) -> i32 {
        self.width + self.lrpad
    }
}

/// Measurement service implemented by renderer backends.
pub trait TextMeasure {
    /// Font height (ascent + descent) used for bar layout.
    fn font_height(&self) -> i32;

    /// Left/right text padding (`dwm`'s `lrpad`).
    fn lrpad(&self) -> i32;

    /// Text advance width without padding.
    fn text_width(&self, text: &str) -> i32;

    /// Advance width with padding (`dwm`'s `TEXTW`).
    fn textw(&self, text: &str) -> i32 {
        self.text_width(text) + self.lrpad()
    }

    /// Full measured extent for a run.
    fn measure(&self, text: &str) -> TextExtent {
        TextExtent {
            width: self.text_width(text),
            height: self.font_height(),
            ascent: self.font_height(),
            lrpad: self.lrpad(),
        }
    }
}

/// Simple deterministic measurement service for layout tests and fake
/// backends: every character advances `char_width` pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedMetrics {
    pub char_width: i32,
    pub font_height: i32,
    pub lrpad: i32,
}

impl FixedMetrics {
    pub const fn new(char_width: i32, font_height: i32, lrpad: i32) -> Self {
        Self {
            char_width,
            font_height,
            lrpad,
        }
    }
}

impl TextMeasure for FixedMetrics {
    fn font_height(&self) -> i32 {
        self.font_height
    }

    fn lrpad(&self) -> i32 {
        self.lrpad
    }

    fn text_width(&self, text: &str) -> i32 {
        text.chars().count() as i32 * self.char_width
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_metrics_measures_characters_and_padding() {
        let m = FixedMetrics::new(7, 19, 19);
        assert_eq!(m.text_width("abcd"), 28);
        assert_eq!(m.lrpad(), 19);
        assert_eq!(m.textw("abcd"), 47);
        let ext = m.measure("ab");
        assert_eq!(ext.width, 14);
        assert_eq!(ext.total_width(), 33);
        assert_eq!(ext.height, 19);
    }
}
