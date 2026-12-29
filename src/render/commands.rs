//! Backend-neutral ordered render commands.
//!
//! Conventions:
//! - Geometry uses the shared logical `Rect` (`x`, `y`, `w`, `h` in logical
//!   pixels). Backends apply output scale/transform before rasterization.
//! - `Color` components are normalized straight (non-premultiplied) sRGB in
//!   `[0.0, 1.0]`. Backends that require premultiplied alpha convert at the
//!   adapter boundary (`Color::premultiplied`).
//! - A `Frame` lists commands in painter's order. Clip and opacity stacks are
//!   explicit push/pop pairs so an adapter never has to guess nesting.
//! - Resources are referenced by opaque stable `ResourceId`s owned by the
//!   renderer resource map; commands never carry native handles.

use crate::tree::Rect;

/// Opaque, stable resource identifier (texture, icon, shaped glyph cache, ...).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ResourceId(pub u64);

impl ResourceId {
    pub const NONE: ResourceId = ResourceId(0);
}

/// Borrowed reference to MPRIS artwork pixel data, carried by the
/// `Artwork` command.  The caller (e.g. `wm.rs`) converts the
/// `Arc<Artwork>` from the MPRIS snapshot into this view so the
/// backend-neutral command layer never references native handles.
#[derive(Clone, Debug)]
pub struct ArtworkRef {
    /// Source pixel buffer: straight-α BGRA, `cover_w × cover_h × 4` bytes.
    pub rgba: Vec<u8>,
    /// Native cover dimensions.
    pub cover_w: u32,
    pub cover_h: u32,
}

/// Straight-alpha normalized sRGB color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Color = Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };
    pub const BLACK: Color = Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    pub const WHITE: Color = Color {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Color {
        Color { r, g, b, a }
    }

    pub const fn opaque(r: f32, g: f32, b: f32) -> Color {
        Color { r, g, b, a: 1.0 }
    }

    /// From a 24-bit `0xRRGGBB` value, matching the existing `col()` helper.
    pub fn from_hex(hex: u32) -> Color {
        Color {
            r: ((hex >> 16) & 0xff) as f32 / 255.0,
            g: ((hex >> 8) & 0xff) as f32 / 255.0,
            b: (hex & 0xff) as f32 / 255.0,
            a: 1.0,
        }
    }

    /// From a `0xAARRGGBB` ARGB value.
    pub fn from_argb(argb: u32) -> Color {
        Color {
            r: ((argb >> 16) & 0xff) as f32 / 255.0,
            g: ((argb >> 8) & 0xff) as f32 / 255.0,
            b: (argb & 0xff) as f32 / 255.0,
            a: ((argb >> 24) & 0xff) as f32 / 255.0,
        }
    }

    /// From the legacy normalized `[r, g, b, a]` arrays used by UI schemes.
    pub const fn from_rgba(c: [f32; 4]) -> Color {
        Color {
            r: c[0],
            g: c[1],
            b: c[2],
            a: c[3],
        }
    }

    /// Back to the normalized `[r, g, b, a]` array adapters pass to legacy
    /// drawing helpers without changing their rounding/caching behavior.
    pub const fn to_rgba(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    pub fn with_alpha(self, a: f32) -> Color {
        Color {
            a: a.clamp(0.0, 1.0),
            ..self
        }
    }

    pub fn scale_alpha(self, factor: f32) -> Color {
        self.with_alpha(self.a * factor)
    }

    /// Premultiplied components for adapters whose blending expects them.
    pub fn premultiplied(self) -> [f32; 4] {
        let a = self.a.clamp(0.0, 1.0);
        [
            self.r.clamp(0.0, 1.0) * a,
            self.g.clamp(0.0, 1.0) * a,
            self.b.clamp(0.0, 1.0) * a,
            a,
        ]
    }
}

/// One ordered draw operation.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Solid axis-aligned rectangle.
    FillRect { rect: Rect, color: Color },
    /// Inside border of `thickness` pixels around `rect`.
    Border {
        rect: Rect,
        thickness: u32,
        color: Color,
    },
    /// Rounded rectangle filled with a solid color (radius is clamped by the
    /// adapter to half the smaller dimension).
    RoundedRect {
        rect: Rect,
        radius: u32,
        color: Color,
    },
    /// Image/icon texture sampled from `src` (or the whole resource) into
    /// `dst`. `opacity` multiplies the source alpha.
    Image {
        resource: ResourceId,
        src: Option<Rect>,
        dst: Rect,
        opacity: f32,
    },
    /// A single-line shaped text run inside `rect`. `lpad` is the fontset
    /// left-padding rule (`drw_text`), `color` is multiplied by `opacity`, and
    /// `background` optionally fills the glyph boxes/background cell the way
    /// the X11 `drw_text` adapter does. The adapter shapes/measures with the
    /// same measurement contract used during layout.
    GlyphRun {
        resource: ResourceId,
        rect: Rect,
        lpad: i32,
        text: String,
        color: Color,
        background: Option<Color>,
        opacity: f32,
    },
    /// Battery gauge icon drawn with Xft/XRender special-casing.
    /// Only the X11 adapter interprets this variant.
    Gauge {
        rect: Rect,
        percent: i32,
        charging: bool,
        /// Foreground color (run-specific, matches legacy paint_runs behavior).
        fg: Color,
        /// Background color (run-specific, matches legacy paint_runs behavior).
        bg: Color,
    },
    /// Scrolling text run — the X11 adapter clips to `rect.w` and offsets
    /// the text by the current `scroll_px` amount, matching the MPRIS
    /// title-scroll behavior.  Only the X11 adapter interprets this variant.
    ScrollText {
        rect: Rect,
        text: String,
        /// Current scroll pixel offset (0 = not scrolling, > 0 = advance by this many pixels).
        scroll: u32,
        /// Foreground color for the scrolling text (preserves per-run status colors).
        fg: Color,
        /// Interpolated 0.0..=1.0 progress bar fill for title overlay.
        progress: Option<f32>,
    },
    /// Pre-rasterized ARGB32 pixels (0xAARRGGBB) composited at `x`, `y`.
    /// Used for icon sprites and gradient fills that require per-pixel alpha.
    ArgbPixels {
        pixels: Vec<u32>,
        w: u32,
        h: u32,
        x: i32,
        y: i32,
    },
    /// MPRIS cover-art compositing: cover-fits the source RGBA into `dst`, then
    /// optionally draws a 3-stop vertical gradient overlay for text readability.
    /// Only the X11 adapter interprets this variant (it uses Xft/XRender to
    /// produce the cover-fit result). The source RGBA is straight-α 32-bit BGRA.
    Artwork {
        /// Cover-fit destination rectangle within the panel.
        dst: Rect,
        /// Source pixel buffer: straight-α BGRA, `cover_w × cover_h × 4` bytes.
        rgba: Vec<u8>,
        /// Native cover dimensions (used for the cover-fit calculation).
        cover_w: u32,
        cover_h: u32,
        /// If true, draw a 3-stop vertical gradient over the cover art
        /// (top 25 % opaque background → bottom 75 % transparent).
        gradient: bool,
        /// Gradient overlay color (only used when `gradient` is true).
        gradient_color: Color,
    },
    PushClip(Rect),
    PopClip,
    PushOpacity(f32),
    PopOpacity,
    PushTransform {
        translate_x: i32,
        translate_y: i32,
        scale: f32,
    },
    PopTransform,
}

/// Ordered commands for one output/frame plus the regions that changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub commands: Vec<Command>,
    pub damage: Vec<Rect>,
}

impl Frame {
    pub fn new() -> Frame {
        Frame::default()
    }

    pub fn push(&mut self, command: Command) {
        self.commands.push(command);
    }

    pub fn damage(&mut self, rect: Rect) {
        self.damage.push(rect);
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn colors_follow_normalized_straight_alpha_convention() {
        let c = Color::from_hex(0x1E1D2D);
        assert!((c.r - 0x1e as f32 / 255.0).abs() < 1e-6);
        assert!((c.g - 0x1d as f32 / 255.0).abs() < 1e-6);
        assert!((c.b - 0x2d as f32 / 255.0).abs() < 1e-6);
        assert_eq!(c.a, 1.0);

        let argb = Color::from_argb(0x80FF_0000);
        assert_eq!(argb.r, 1.0);
        assert_eq!(argb.g, 0.0);
        assert_eq!(argb.b, 0.0);
        assert!((argb.a - 128.0 / 255.0).abs() < 1e-6);

        let p = Color::new(1.0, 0.5, 0.0, 0.5).premultiplied();
        assert_eq!(p, [0.5, 0.25, 0.0, 0.5]);
    }

    #[test]
    fn frame_preserves_painter_order_and_damage() {
        let mut f = Frame::new();
        f.push(Command::FillRect {
            rect: rect(0, 0, 100, 20),
            color: Color::from_hex(0x1E1D2D),
        });
        f.push(Command::PushClip(rect(0, 0, 50, 20)));
        f.push(Command::GlyphRun {
            resource: ResourceId(7),
            rect: rect(4, 2, 40, 16),
            lpad: 2,
            text: "hello".into(),
            color: Color::WHITE,
            background: Some(Color::BLACK),
            opacity: 1.0,
        });
        f.push(Command::PopClip);
        f.damage(rect(0, 0, 100, 20));

        assert_eq!(f.commands.len(), 4);
        assert!(matches!(f.commands[0], Command::FillRect { .. }));
        assert!(matches!(f.commands[1], Command::PushClip(_)));
        assert!(matches!(f.commands[3], Command::PopClip));
        assert_eq!(f.damage.len(), 1);
    }
}
