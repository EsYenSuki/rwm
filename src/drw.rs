//! Rust port of AnDWM's `drw.c`. Every bar section is drawn with Xlib, Xft and
//! XRender into one offscreen pixmap on the window manager's Xlib display, then
//! copied into the bar window with `XCopyArea` and flushed. There is no CPU
//! canvas, no glyph rasterization and no GPU readback in this path.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char, c_int};
use std::ptr;

use image::imageops::{FilterType, resize};

use x11::xft::{
    XftColor, XftColorAllocValue, XftColorFree, XftDraw, XftDrawChange, XftDrawCreate,
    XftDrawDestroy, XftDrawSetClip, XftDrawSetClipRectangles, XftDrawStringUtf8, XftFont,
    XftFontOpenName, XftTextExtentsUtf8,
};
use x11::xlib::{self, Display, Drawable, GC, Pixmap, Visual, XImage, XRectangle, ZPixmap};
use x11::xrender::{self, Picture, XGlyphInfo, XLinearGradient, XPointFixed, XRenderColor};

use crate::bar::{
    BORDERPX, CLOCKPAD, CLRBORDER, HORIZPADBAR, MPRIS_CONTROL_W, MPRIS_SCROLL_PAD, MPRIS_WIDTH,
    Metrics, Scheme, VERTPADBAR, col, mpris_slider_span, scheme_norm, scheme_title,
};
use crate::status::{Status, StatusToken};
use crate::text::Op;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn fixed(v: f64) -> i32 {
    (v * 65536.0) as i32
}

fn u16color(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * 65535.0).round() as u16
}

fn color_key(c: [f32; 4]) -> u32 {
    u32::from((c[3].clamp(0.0, 1.0) * 255.0).round() as u8) << 24
        | u32::from((c[0].clamp(0.0, 1.0) * 255.0).round() as u8) << 16
        | u32::from((c[1].clamp(0.0, 1.0) * 255.0).round() as u8) << 8
        | u32::from((c[2].clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// Supersampling factor for the battery raster. The shapes are tiny, so 8×8
/// samples per pixel gives smooth edges at a negligible cost (and the result
/// is cached between state changes).
const BATTERY_AA: usize = 8;

/// Signed distance to a rounded rectangle: negative inside, zero on the edge.
fn rounded_rect_distance(x: f64, y: f64, cx: f64, cy: f64, hw: f64, hh: f64, r: f64) -> f64 {
    let qx = (x - cx).abs() - (hw - r);
    let qy = (y - cy).abs() - (hh - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// The terminal is the right half of a circle, with a 1-unit gap after the
/// rectangle: centre (46, 12.5), radius 5 in 51×25 space. It ends exactly at
/// the right edge of the gauge.
fn battery_nub_inside(x: f64, y: f64) -> bool {
    x >= 46.0 && (x - 46.0).hypot(y - 12.5) <= 5.0
}

fn point_in_polygon(x: f64, y: f64, pts: &[(f64, f64)]) -> bool {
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
fn battery_pixels(
    gauge: crate::status::BatteryGauge,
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
                    if battery_nub_inside(px, py) {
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
            pixels.push(
                byte(alpha) << 24 | byte(r) << 16 | byte(g) << 8 | byte(b),
            );
        }
    }
    pixels
}

/// Cached artwork picture: `XRenderComposite` uses it directly, so a new cover
/// only uploads pixels when the artwork (or the panel size) actually changes.
/// Holding the `Arc` keeps its address reserved, so a later cover cannot reuse
/// the same key after the MPRIS snapshot is replaced.
struct CachedArtwork {
    art: std::sync::Arc<crate::mpris::Artwork>,
    w: u32,
    h: u32,
    pixmap: Pixmap,
    picture: Picture,
}

/// The focused client's icon as an XRender picture. `id` is the version of the
/// decoded `_NET_WM_ICON` pixel data; a changed property uploads a new pixmap.
struct CachedClientIcon {
    id: u64,
    w: u32,
    h: u32,
    pixmap: Pixmap,
    picture: Picture,
}

/// One dock icon's source picture. Dock icons are uploaded once at their
/// decoded size and scaled by the XRender transform for every magnification
/// step, so moving the pointer never re-uploads pixels.
struct CachedDockIcon {
    w: u32,
    h: u32,
    pixmap: Pixmap,
    picture: Picture,
}

/// The battery raster only changes with its state, colors and bar height.
#[derive(Clone, Copy, PartialEq, Eq)]
struct BatteryKey {
    percent: i32,
    charging: bool,
    bolt_x: i32,
    fg: u32,
    bg: u32,
    w: u32,
    h: u32,
}

struct CachedBattery {
    key: BatteryKey,
    pixmap: Pixmap,
    picture: Picture,
}

/// The clock text and its background only change with the text, the focus
/// state and the box size, not with the animated width around them.
#[derive(Clone, PartialEq, Eq)]
struct ClockTextKey {
    text: String,
    w: i32,
    h: i32,
}

struct CachedClockText {
    key: ClockTextKey,
    pixmap: Pixmap,
    picture: Picture,
}

/// The drawing context: one display, one offscreen drawable, one GC, one Xft
/// drawable and one XRender picture, exactly like C's `Drw`.
pub struct Drw {
    dpy: *mut Display,
    screen: c_int,
    root: Drawable,
    visual: *mut Visual,
    colormap: u64,
    depth: u32,
    w: u32,
    h: u32,
    /// Size of the backing pixmap, which can be larger than `w` x `h`.
    alloc_w: u32,
    alloc_h: u32,
    drawable: Pixmap,
    picture: Picture,
    gc: GC,
    xft_draw: *mut XftDraw,
    colors: HashMap<u32, XftColor>,
    artwork: Option<CachedArtwork>,
    client_icon: Option<CachedClientIcon>,
    dock_icons: HashMap<u64, CachedDockIcon>,
    battery: Option<CachedBattery>,
    clock_text: Option<CachedClockText>,
    battery_font: *mut XftFont,
}

impl Drw {
    pub fn dpy(&self) -> *mut Display {
        self.dpy
    }

    /// Wait until the X server has processed everything queued on this
    /// connection. Needed before reusing a drawable that an EGL surface writes
    /// to directly, because those writes bypass the Xlib request stream.
    pub fn sync(&self) {
        unsafe {
            xlib::XSync(self.dpy, xlib::False);
        }
    }

    pub fn screen(&self) -> c_int {
        self.screen
    }

    pub fn new(dpy: *mut Display, screen: c_int, root: Drawable) -> Result<Drw> {
        unsafe {
            let visual = xlib::XDefaultVisual(dpy, screen);
            if visual.is_null() {
                return Err("no default visual".into());
            }
            Self::with_visual(
                dpy,
                screen,
                root,
                visual,
                xlib::XDefaultColormap(dpy, screen),
                xlib::XDefaultDepth(dpy, screen) as u32,
            )
        }
    }

    /// Build a drawing context on a specific visual. The clipboard strip needs
    /// the bar's ARGB visual so its translucent panel can be painted directly
    /// into the shared center window.
    pub fn with_visual(
        dpy: *mut Display,
        screen: c_int,
        root: Drawable,
        visual: *mut Visual,
        colormap: u64,
        depth: u32,
    ) -> Result<Drw> {
        unsafe {
            if visual.is_null() {
                return Err("no visual".into());
            }
            let drawable = xlib::XCreatePixmap(dpy, root, 1, 1, depth);
            let format = xrender::XRenderFindVisualFormat(dpy, visual);
            let picture = if format.is_null() {
                0
            } else {
                xrender::XRenderCreatePicture(dpy, drawable, format, 0, ptr::null())
            };
            let gc = xlib::XCreateGC(dpy, root, 0, ptr::null_mut());
            xlib::XSetLineAttributes(dpy, gc, 1, xlib::LineSolid, xlib::CapButt, xlib::JoinMiter);
            let xft_draw = XftDrawCreate(dpy, drawable, visual, colormap);
            if drawable == 0 || gc.is_null() || xft_draw.is_null() {
                return Err("cannot create drawing context".into());
            }
            Ok(Drw {
                dpy,
                screen,
                root,
                visual,
                colormap,
                depth,
                w: 1,
                h: 1,
                alloc_w: 1,
                alloc_h: 1,
                drawable,
                picture,
                gc,
                xft_draw,
                colors: HashMap::new(),
                artwork: None,
                client_icon: None,
                dock_icons: HashMap::new(),
                battery: None,
                clock_text: None,
                battery_font: ptr::null_mut(),
            })
        }
    }

    /// dwm's `drw_resize`: the new size is used by every following draw call.
    /// The offscreen pixmap only grows: the animated clock changes width many
    /// times a second, and reallocating the pixmap and pictures each time was
    /// the bulk of its per-frame cost. Every draw call passes its own extent,
    /// so a larger backing store changes nothing visible.
    pub fn resize(&mut self, w: u32, h: u32) {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == (self.w, self.h) {
            return;
        }
        if w > self.alloc_w || h > self.alloc_h {
            let (aw, ah) = (w.max(self.alloc_w), h.max(self.alloc_h));
            unsafe {
                if self.picture != 0 {
                    xrender::XRenderFreePicture(self.dpy, self.picture);
                }
                xlib::XFreePixmap(self.dpy, self.drawable);
                self.drawable = xlib::XCreatePixmap(self.dpy, self.root, aw, ah, self.depth);
                let format = xrender::XRenderFindVisualFormat(self.dpy, self.visual);
                self.picture = if format.is_null() {
                    0
                } else {
                    xrender::XRenderCreatePicture(self.dpy, self.drawable, format, 0, ptr::null())
                };
                XftDrawChange(self.xft_draw, self.drawable);
            }
            self.alloc_w = aw;
            self.alloc_h = ah;
        }
        self.w = w;
        self.h = h;
        // The picture now outlives size changes, so a clip left by an earlier
        // draw would otherwise keep clipping the next one.
        self.clear_clip();
    }

    /// Allocates a color once, like `drw_clr_create`, and reuses it afterward.
    /// Status strings and theme colors both come through here.
    fn color(&mut self, c: [f32; 4]) -> XftColor {
        let key = color_key(c);
        if let Some(clr) = self.colors.get(&key) {
            return *clr;
        }
        let render = XRenderColor {
            red: u16color(c[0]),
            green: u16color(c[1]),
            blue: u16color(c[2]),
            alpha: u16color(c[3]),
        };
        let mut clr: XftColor = unsafe { std::mem::zeroed() };
        unsafe {
            if XftColorAllocValue(self.dpy, self.visual, self.colormap, &render, &mut clr) == 0 {
                static WARNED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if c[3] < 0.999 && !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    eprintln!(
                        "rwm: XftColorAllocValue failed for a translucent color; \
                         transparency will not render"
                    );
                }
                clr.color = XRenderColor {
                    red: 0xffff,
                    green: 0xffff,
                    blue: 0xffff,
                    alpha: 0xffff,
                };
                clr.pixel = xlib::XWhitePixel(self.dpy, self.screen);
            }
        }
        self.colors.insert(key, clr);
        clr
    }

    /// dwm's `drw_rect` with filled = 1.
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: [f32; 4]) {
        if w <= 0 || h <= 0 {
            return;
        }
        let clr = self.color(c);
        unsafe {
            xlib::XSetForeground(self.dpy, self.gc, clr.pixel);
            xlib::XFillRectangle(self.dpy, self.drawable, self.gc, x, y, w as u32, h as u32);
        }
    }

    /// Fill a region with an ARGB solid color via an XRender fill picture.
    /// Unlike `fill_rect` (which uses the root-depth GC and so cannot draw on an
    /// ARGB-depth offscreen pixmap), this is visual/depth-safe and works for
    /// both the MPRIS volume track and the clipboard's opaque panel background.
    pub fn rect_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, c: [f32; 4]) {
        if w <= 0 || h <= 0 || self.picture == 0 {
            return;
        }
        let color = XRenderColor {
            red: u16color(c[0]),
            green: u16color(c[1]),
            blue: u16color(c[2]),
            alpha: u16color(c[3]),
        };
        unsafe {
            let solid = xrender::XRenderCreateSolidFill(self.dpy, &color);
            if solid != 0 {
                xrender::XRenderComposite(
                    self.dpy,
                    xrender::PictOpOver,
                    solid,
                    0,
                    self.picture,
                    0,
                    0,
                    0,
                    0,
                    x,
                    y,
                    w as u32,
                    h as u32,
                );
                xrender::XRenderFreePicture(self.dpy, solid);
            }
        }
    }

    fn clear_clip(&self) {
        let r = XRectangle {
            x: 0,
            y: 0,
            width: self.w.min(u16::MAX as u32) as u16,
            height: self.h.min(u16::MAX as u32) as u16,
        };
        unsafe {
            XftDrawSetClip(self.xft_draw, ptr::null_mut());
            if self.picture != 0 {
                xrender::XRenderSetPictureClipRectangles(self.dpy, self.picture, 0, 0, &r, 1);
            }
        }
    }

    fn set_clip(&self, x: i32, y: i32, w: i32, h: i32) {
        let r = XRectangle {
            x: x as i16,
            y: y as i16,
            width: w.max(0) as u16,
            height: h.max(0) as u16,
        };
        unsafe {
            XftDrawSetClipRectangles(self.xft_draw, 0, 0, &r, 1);
            if self.picture != 0 {
                xrender::XRenderSetPictureClipRectangles(self.dpy, self.picture, 0, 0, &r, 1);
            }
        }
    }

    /// Restrict Xft text and XRender composites to a rectangle on the canvas.
    pub fn clip_rect(&self, x: i32, y: i32, w: i32, h: i32) {
        self.set_clip(x, y, w, h);
    }

    /// Restore drawing to the full canvas after `clip_rect`.
    pub fn reset_clip(&self) {
        self.clear_clip();
    }

    /// Draws the `drw_text` steps: `XFillRectangle` for the background and
    /// `XftDrawStringUtf8` for each glyph run.
    fn draw_ops(&mut self, m: &Metrics, ops: &[Op], fg: [f32; 4], bg: Option<[f32; 4]>) {
        let fg = self.color(fg);
        let bg = bg.map(|c| self.color(c));
        for op in ops {
            match *op {
                Op::Fill { x, y, w, h } => {
                    if let Some(bg) = bg {
                        unsafe {
                            xlib::XSetForeground(self.dpy, self.gc, bg.pixel);
                            xlib::XFillRectangle(self.dpy, self.drawable, self.gc, x, y, w, h);
                        }
                    }
                }
                Op::Text {
                    font,
                    x,
                    baseline,
                    ref text,
                } => unsafe {
                    XftDrawStringUtf8(
                        self.xft_draw,
                        &fg,
                        m.xft(font),
                        x,
                        baseline,
                        text.as_ptr(),
                        text.len() as c_int,
                    );
                },
            }
        }
    }

    /// dwm's `drw_text`.
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        m: &Metrics,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        lpad: i32,
        text: &str,
        s: Scheme,
    ) {
        self.clear_clip();
        let ops = m.text_ops(x, y, w, h, lpad, text);
        self.draw_ops(m, &ops, s.fg, Some(s.bg));
    }

    /// `drw_text` without the background fill: artwork stays visible behind the
    /// MPRIS controls and the scrolling status text.
    #[allow(clippy::too_many_arguments)]
    pub fn text_transparent(
        &mut self,
        m: &Metrics,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        lpad: i32,
        text: &str,
        fg: [f32; 4],
    ) {
        let ops = m.text_ops(x, y, w, h, lpad, text);
        self.draw_ops(m, &ops, fg, None);
    }

    /// dwm's `drw_text_scroll_progress`: fill the field, clip it, then draw the
    /// text at `-1/0/+1` cycles so it wraps seamlessly.
    #[allow(clippy::too_many_arguments)]
    fn scroll_text(
        &mut self,
        m: &Metrics,
        x: i32,
        y: i32,
        h: i32,
        text: &str,
        fg: [f32; 4],
        progress: Option<f32>,
        scroll: u32,
    ) {
        let field_w = (m.text_width(text) + 2 * MPRIS_SCROLL_PAD).clamp(1, MPRIS_WIDTH);
        let text_w = m.text_width(text).max(1);
        self.rect(x, y, field_w, h, col(0xA6DA95));
        if let Some(progress) = progress {
            let pw = (field_w as f32 * progress.clamp(0.0, 1.0)).round() as i32;
            self.rect(x, y, pw, h, col(0xB8E9B4));
        }
        let cycle = text_w + 32;
        let offset = if text_w + 2 * MPRIS_SCROLL_PAD > MPRIS_WIDTH {
            scroll as i32 % cycle
        } else {
            0
        };
        self.set_clip(x + MPRIS_SCROLL_PAD, y, field_w - 2 * MPRIS_SCROLL_PAD, h);
        for copy in -1..=1 {
            let tx = x + MPRIS_SCROLL_PAD - offset + copy * cycle;
            if tx < x + field_w && tx + text_w > x + MPRIS_SCROLL_PAD {
                self.text_transparent(m, tx, y, text_w, h, 0, text, fg);
            }
        }
        self.clear_clip();
    }

    /// dwm's `drw_pic`: one `XRenderComposite` of a cached picture.
    fn pic(&self, x: i32, y: i32, w: u32, h: u32, picture: Picture) {
        if picture == 0 || self.picture == 0 {
            return;
        }
        unsafe {
            xrender::XRenderComposite(
                self.dpy,
                xrender::PictOpOver,
                picture,
                0,
                self.picture,
                0,
                0,
                0,
                0,
                x,
                y,
                w,
                h,
            );
        }
    }

    /// The 3-stop gradient dwm composites over the MPRIS cover art in one pass.
    fn gradient(&mut self, x: i32, y: i32, w: u32, h: u32, bg: [f32; 4]) {
        if self.picture == 0 {
            return;
        }
        let rgb = XRenderColor {
            red: u16color(bg[0]),
            green: u16color(bg[1]),
            blue: u16color(bg[2]),
            alpha: 0xffff,
        };
        let clear = XRenderColor {
            red: rgb.red,
            green: rgb.green,
            blue: rgb.blue,
            alpha: 0,
        };
        let colors = [rgb, rgb, clear];
        let stops = [fixed(0.0), fixed(0.25), fixed(1.0)];
        let linear = XLinearGradient {
            p1: XPointFixed { x: 0, y: 0 },
            p2: XPointFixed {
                x: 0,
                y: fixed(h as f64),
            },
        };
        unsafe {
            let overlay = xrender::XRenderCreateLinearGradient(
                self.dpy,
                &linear,
                stops.as_ptr(),
                colors.as_ptr(),
                stops.len() as c_int,
            );
            if overlay != 0 {
                xrender::XRenderComposite(
                    self.dpy,
                    xrender::PictOpOver,
                    overlay,
                    0,
                    self.picture,
                    0,
                    0,
                    0,
                    0,
                    x,
                    y,
                    w,
                    h,
                );
                xrender::XRenderFreePicture(self.dpy, overlay);
            }
        }
    }

    /// dwm's `drw_map`: copy the drawable into the window and flush, so a resize
    /// never leaves a new window size with old pixels.
    pub fn map(&self, win: Drawable, w: u32, h: u32) {
        unsafe {
            xlib::XCopyArea(self.dpy, self.drawable, win, self.gc, 0, 0, w, h, 0, 0);
            xlib::XFlush(self.dpy);
        }
    }

    /// Solid rectangle in the offscreen drawable, used to lay out the Finder
    /// background before its faded picture is composited into the frame.
    pub fn fill_rect(&self, x: i32, y: i32, w: u32, h: u32, rgb: [f32; 4]) {
        let pixel = ((rgb[0].clamp(0.0, 1.0) * 255.0).round() as u32) << 16
            | ((rgb[1].clamp(0.0, 1.0) * 255.0).round() as u32) << 8
            | ((rgb[2].clamp(0.0, 1.0) * 255.0).round() as u32)
            | 0xff00_0000;
        unsafe {
            xlib::XSetForeground(self.dpy, self.gc, pixel as u64);
            xlib::XFillRectangle(self.dpy, self.drawable, self.gc, x, y, w, h);
        }
    }

    /// Composite an ARGB32 source picture (the EGL rendering surface) onto an
    /// ARGB window. `fade == 3` applies dwm's accelerating 12-stop vertical
    /// opacity ramp from `drw_map_alpha`; `fade == 0` is a plain `PictOpSrc`
    /// copy. This is the bridge between the OpenGL finder and the ARGB clock
    /// bar window.
    pub fn map_picture(
        &self,
        src: xrender::Picture,
        win: Drawable,
        visual: *mut Visual,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        fade: u8,
    ) {
        unsafe {
            let format = xrender::XRenderFindVisualFormat(self.dpy, visual);
            if format.is_null() || src == 0 || w == 0 || h == 0 {
                return;
            }
            let dest = xrender::XRenderCreatePicture(self.dpy, win, format, 0, ptr::null());
            if dest == 0 {
                return;
            }
            let clear = xrender::XRenderColor {
                red: 0,
                green: 0,
                blue: 0,
                alpha: 0,
            };
            xrender::XRenderFillRectangle(self.dpy, xrender::PictOpSrc, dest, &clear, x, y, w, h);
            let mask = if fade == 0 {
                0
            } else {
                Self::fade_mask(self.dpy, fade, h)
            };
            if mask != 0 {
                xrender::XRenderComposite(
                    self.dpy,
                    xrender::PictOpOver,
                    src,
                    mask,
                    dest,
                    x,
                    y,
                    0,
                    0,
                    x,
                    y,
                    w,
                    h,
                );
                xrender::XRenderFreePicture(self.dpy, mask);
            } else {
                xrender::XRenderComposite(
                    self.dpy,
                    xrender::PictOpSrc,
                    src,
                    0,
                    dest,
                    x,
                    y,
                    0,
                    0,
                    x,
                    y,
                    w,
                    h,
                );
            }
            xrender::XRenderFreePicture(self.dpy, dest);
            xlib::XFlush(self.dpy);
        }
    }

    /// The offscreen picture that `map()` copies into a bar window. The finder
    /// composes it into its frame pixmap to obtain the same background colour
    /// and vertical opacity ramp as dwm's `drw_map_alpha`.
    pub fn picture(&self) -> xrender::Picture {
        self.picture
    }

    /// Clear the offscreen drawable to fully transparent. Needed before
    /// compositing an ARGB popup; `fill_rect` cannot erase to alpha zero.
    pub fn clear(&mut self) {
        if self.picture == 0 {
            return;
        }
        unsafe {
            let transparent = xrender::XRenderColor {
                red: 0,
                green: 0,
                blue: 0,
                alpha: 0,
            };
            let solid = xrender::XRenderCreateSolidFill(self.dpy, &transparent);
            if solid != 0 {
                xrender::XRenderComposite(
                    self.dpy,
                    xrender::PictOpSrc,
                    solid,
                    0,
                    self.picture,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    self.w,
                    self.h,
                );
                xrender::XRenderFreePicture(self.dpy, solid);
            }
        }
    }

    /// Composite premultiplied `0xAARRGGBB` pixels into this drawable with
    /// `PictOpOver`, so the caller can build antialiased rounded cards on the
    /// CPU and still get XRender-quality blending.
    pub fn composite_argb(&self, pixels: &[u32], w: u32, h: u32, x: i32, y: i32) {
        if self.picture == 0 {
            return;
        }
        let Some((pixmap, picture)) = self.argb_picture(pixels, w, h) else {
            return;
        };
        unsafe {
            xrender::XRenderComposite(
                self.dpy,
                xrender::PictOpOver,
                picture,
                0,
                self.picture,
                0,
                0,
                0,
                0,
                x,
                y,
                w,
                h,
            );
            xrender::XRenderFreePicture(self.dpy, picture);
            xlib::XFreePixmap(self.dpy, pixmap);
        }
    }

    /// Composite an ARGB image into the offscreen frame with the same vertical
    /// opacity ramp used by `map_picture(..., fade = 3)`. Keeping the fade in
    /// the offscreen frame lets callers add opaque content afterward and
    /// present the completed frame in one operation.
    pub fn composite_argb_faded(&self, pixels: &[u32], w: u32, h: u32, fade: u8) {
        if self.picture == 0 || w == 0 || h == 0 {
            return;
        }
        let Some((pixmap, source)) = self.argb_picture(pixels, w, h) else {
            return;
        };
        unsafe {
            let mask = Self::fade_mask(self.dpy, fade, h);
            if mask != 0 {
                xrender::XRenderComposite(
                    self.dpy,
                    xrender::PictOpOver,
                    source,
                    mask,
                    self.picture,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    w,
                    h,
                );
                xrender::XRenderFreePicture(self.dpy, mask);
            } else {
                xrender::XRenderComposite(
                    self.dpy,
                    xrender::PictOpOver,
                    source,
                    0,
                    self.picture,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    w,
                    h,
                );
            }
            xrender::XRenderFreePicture(self.dpy, source);
            xlib::XFreePixmap(self.dpy, pixmap);
        }
    }

    /// Composite an existing ARGB picture with the vertical opacity ramp into
    /// this offscreen frame.
    #[allow(dead_code)]
    pub fn blend_picture_faded(&self, src: xrender::Picture, w: u32, h: u32, fade: u8) {
        if self.picture == 0 || src == 0 || w == 0 || h == 0 {
            return;
        }
        unsafe {
            let mask = Self::fade_mask(self.dpy, fade, h);
            if mask != 0 {
                xrender::XRenderComposite(
                    self.dpy,
                    xrender::PictOpOver,
                    src,
                    mask,
                    self.picture,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    w,
                    h,
                );
                xrender::XRenderFreePicture(self.dpy, mask);
            } else {
                xrender::XRenderComposite(
                    self.dpy,
                    xrender::PictOpOver,
                    src,
                    0,
                    self.picture,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    w,
                    h,
                );
            }
        }
    }

    /// Blend an EGL/XRender picture over this offscreen frame.
    pub fn blend_picture_into_frame(&self, src: xrender::Picture, w: u32, h: u32) {
        if self.picture == 0 || src == 0 || w == 0 || h == 0 {
            return;
        }
        unsafe {
            xrender::XRenderComposite(
                self.dpy,
                xrender::PictOpOver,
                src,
                0,
                self.picture,
                0,
                0,
                0,
                0,
                0,
                0,
                w,
                h,
            );
        }
    }

    /// Replace a window region from one completed ARGB frame in a single
    /// XRender request. Unlike `map_picture`, this does not clear the target in
    /// a separate operation first.
    pub fn present_picture(
        &self,
        src: xrender::Picture,
        win: Drawable,
        visual: *mut Visual,
        w: u32,
        h: u32,
    ) {
        if src == 0 || w == 0 || h == 0 {
            return;
        }
        unsafe {
            let format = xrender::XRenderFindVisualFormat(self.dpy, visual);
            if format.is_null() {
                return;
            }
            let dest = xrender::XRenderCreatePicture(self.dpy, win, format, 0, ptr::null());
            if dest == 0 {
                return;
            }
            xrender::XRenderComposite(
                self.dpy,
                xrender::PictOpSrc,
                src,
                0,
                dest,
                0,
                0,
                0,
                0,
                0,
                0,
                w,
                h,
            );
            xrender::XRenderFreePicture(self.dpy, dest);
            xlib::XFlush(self.dpy);
        }
    }

    /// `XRenderComposite(PictOpOver, src, None, dst)` for an ARGB32 source and
    /// an ARGB32 destination. Layers a transparent surface over an existing
    /// frame without clearing it.
    pub fn blend_picture(
        &self,
        src: xrender::Picture,
        dst: Drawable,
        visual: *mut Visual,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
    ) {
        unsafe {
            let format = xrender::XRenderFindVisualFormat(self.dpy, visual);
            if format.is_null() || src == 0 || w == 0 || h == 0 {
                return;
            }
            let dest = xrender::XRenderCreatePicture(self.dpy, dst, format, 0, ptr::null());
            if dest == 0 {
                return;
            }
            xrender::XRenderComposite(
                self.dpy,
                xrender::PictOpOver,
                src,
                0,
                dest,
                0,
                0,
                0,
                0,
                x,
                y,
                w,
                h,
            );
            xrender::XRenderFreePicture(self.dpy, dest);
            xlib::XFlush(self.dpy);
        }
    }

    fn fade_mask(dpy: *mut Display, fade: u8, h: u32) -> xrender::Picture {
        const ALPHAS: [u16; 12] = [
            0xffff, 0xffff, 0xfd70, 0xf851, 0xed70, 0xdeb8, 0xca3d, 0xb0a3, 0x91ff, 0x6df4, 0x451e,
            0x0000,
        ];
        unsafe {
            let mut stops = [0i32; 12];
            let mut colors = [xrender::XRenderColor {
                red: 0,
                green: 0,
                blue: 0,
                alpha: 0,
            }; 12];
            let count = if fade == 3 { 12 } else { 2 };
            if fade == 3 {
                // dwm's fade=3 override: the first two stops are both at zero,
                // then every tenth of the popup height. XDoubleToFixed truncates.
                const STOPS: [i32; 12] = [
                    0, 0, 6553, 13107, 19660, 26214, 32768, 39321, 45875, 52428, 58982, 65536,
                ];
                stops.copy_from_slice(&STOPS);
                for (i, color) in colors.iter_mut().enumerate() {
                    color.alpha = ALPHAS[i];
                }
            } else {
                stops[0] = 0;
                stops[1] = 65536;
                colors[0].alpha = 0;
                colors[1].alpha = 0xffff;
            }
            let linear = xrender::XLinearGradient {
                p1: xrender::XPointFixed { x: 0, y: 0 },
                p2: xrender::XPointFixed {
                    x: 0,
                    y: (h as i64 * 65536) as i32,
                },
            };
            xrender::XRenderCreateLinearGradient(
                dpy,
                &linear,
                stops.as_ptr(),
                colors.as_ptr(),
                count as i32,
            )
        }
    }

    /// Execute shared renderer-neutral UI commands with the X11 primitives.
    ///
    /// Phase 3 adapts the bar sections rewritten so far (tags, keyboard
    /// layout). Unsupported command kinds return an error rather than
    /// silently changing output.
    pub fn execute_commands(
        &mut self,
        m: &Metrics,
        commands: &[crate::render::commands::Command],
    ) -> std::result::Result<(), &'static str> {
        self.execute_commands_inner(Some(m), commands)
    }

    fn execute_commands_inner(
        &mut self,
        m: Option<&Metrics>,
        commands: &[crate::render::commands::Command],
    ) -> std::result::Result<(), &'static str> {
        use crate::render::commands::Command;
        for cmd in commands {
            match cmd {
                Command::FillRect { rect, color } => {
                    self.rect(
                        rect.x,
                        rect.y,
                        rect.w as i32,
                        rect.h as i32,
                        color.to_rgba(),
                    );
                }
                Command::Image {
                    resource,
                    src,
                    dst,
                    opacity,
                } => {
                    if *opacity != 1.0 || src.is_some() {
                        return Err("X11 bar adapter does not support image crop/opacity");
                    }
                    let picture = self
                        .client_icon
                        .as_ref()
                        .filter(|cached| {
                            cached.id == resource.0
                                && cached.w == dst.w
                                && cached.h == dst.h
                        })
                        .map(|cached| cached.picture);
                    let Some(picture) = picture else {
                        return Err("X11 bar adapter: unresolved image resource");
                    };
                    self.pic(dst.x, dst.y, dst.w, dst.h, picture);
                }
                Command::GlyphRun {
                    rect,
                    lpad,
                    text,
                    color,
                    background,
                    opacity,
                    ..
                } => {
                    let Some(m) = m else {
                        return Err("X11 bar adapter: glyph command requires metrics");
                    };
                    if *opacity != 1.0 {
                        return Err("X11 bar adapter does not support glyph opacity");
                    }
                    if let Some(bg) = background {
                        let scheme = Scheme {
                            fg: color.to_rgba(),
                            bg: bg.to_rgba(),
                        };
                        self.text(
                            m,
                            rect.x,
                            rect.y,
                            rect.w as i32,
                            rect.h as i32,
                            *lpad,
                            text,
                            scheme,
                        );
                    } else {
                        self.text_transparent(
                            m,
                            rect.x,
                            rect.y,
                            rect.w as i32,
                            rect.h as i32,
                            *lpad,
                            text,
                            color.to_rgba(),
                        );
                    }
                }
                _ => return Err("X11 bar adapter: unsupported render command"),
            }
        }
        Ok(())
    }

    /// Tags row of dwm's `drawbar()` via the shared bar command model.
    pub fn tags(&mut self, m: &Metrics, w: i32, occ: u32, selected: u32) {
        let bh = self.h as i32;
        let cmds = crate::ui::bar::tags_commands(
            m,
            w,
            bh,
            occ,
            selected,
        );
        if let Err(err) = self.execute_commands(m, &cmds) {
            eprintln!("rwm: tags bar adapter: {err}");
        }
    }

    /// Title row of dwm's `drawbar()`. The focused window's application icon
    /// takes the place of the Arch launcher; the glyph stays as the fallback
    /// for windows that publish no `_NET_WM_ICON`.
    pub fn title(
        &mut self,
        m: &Metrics,
        w: i32,
        name: Option<&str>,
        _focused: bool,
        icon: Option<&crate::icon::ClientIcon>,
    ) {
        let bh = self.h as i32;
        // Resolve/upload the icon first so layout only emits an Image command
        // when the backend actually has a picture, matching the legacy
        // fallback-to-launchers branch.
        let icon = icon.and_then(|icon| {
            self.client_icon_picture(icon)?;
            Some(crate::ui::bar::BarIcon {
                resource: crate::render::commands::ResourceId(icon.id),
                width: icon.width,
                height: icon.height,
            })
        });
        let cmds = crate::ui::bar::title_commands(m, w, bh, name, icon);
        if let Err(err) = self.execute_commands(m, &cmds) {
            eprintln!("rwm: title bar adapter: {err}");
        }
    }

    /// Keyboard layout section via the shared bar command model.
    pub fn kb(&mut self, m: &Metrics, w: i32, text: &str, _focused: bool) {
        let bh = self.h as i32;
        let cmds = crate::ui::bar::kb_commands(m, w, bh, text);
        if let Err(err) = self.execute_commands(m, &cmds) {
            eprintln!("rwm: kb bar adapter: {err}");
        }
    }

    /// Status2d bar for a custom root-window string. The built-in cells use
    /// `status_runs` instead; this path only exists for `xsetroot -name`.
    pub fn status(&mut self, m: &Metrics, w: i32, text: &str, scroll: u32, progress: Option<f32>) {
        let bh = self.h as i32;
        self.rect(0, 0, w, bh, col(CLRBORDER));
        self.status_contents(m, w, bh, bh, text, scroll, progress, false);
    }

    /// Paints typed status runs directly. Every color and position is already
    /// decided by `Status::runs`, so nothing here reads markup characters.
    pub fn status_runs(
        &mut self,
        m: &Metrics,
        w: i32,
        status: &Status,
        scroll: u32,
        progress: Option<f32>,
    ) {
        let bh = self.h as i32;
        let sbh = bh - BORDERPX * 2;
        let norm = scheme_norm();
        self.rect(0, 0, w, bh, col(CLRBORDER));
        self.rect(0, BORDERPX, w, sbh, norm.bg);
        let y = BORDERPX + VERTPADBAR / 2;
        self.paint_runs(
            m,
            &status.runs(),
            y,
            sbh - VERTPADBAR,
            scroll,
            progress,
            false,
        );
    }

    /// Shared run painter. `expanded` leaves the bar's default background
    /// transparent so artwork shows through in the MPRIS panel, matching the
    /// old `status_contents(..., expanded = true)` behaviour.
    #[allow(clippy::too_many_arguments)]
    fn paint_runs(
        &mut self,
        m: &Metrics,
        runs: &[crate::status::StatusRun],
        y: i32,
        h: i32,
        scroll: u32,
        progress: Option<f32>,
        expanded: bool,
    ) {
        let mut x = HORIZPADBAR / 2;
        for run in runs {
            let fg = col(run.fg);
            if let Some(gauge) = run.battery {
                let w = crate::status::battery_width(h);
                self.battery(m, x, y, h, gauge, fg, col(run.bg));
                x += w;
                continue;
            }
            if run.scroll {
                self.scroll_text(m, x, y, h, &run.text, fg, progress, scroll);
                x += (m.text_width(&run.text) + 2 * MPRIS_SCROLL_PAD).clamp(1, MPRIS_WIDTH);
            } else if !run.text.is_empty() {
                let tw = m.text_width(&run.text);
                let cell_bg = if expanded && run.bg == CLRBORDER {
                    [0.0; 4]
                } else {
                    col(run.bg)
                };
                if cell_bg == [0.0; 4] {
                    self.text_transparent(m, x, y, tw, h, 0, &run.text, fg);
                } else {
                    self.text(m, x, y, tw, h, 0, &run.text, Scheme { fg, bg: cell_bg });
                }
                x += tw;
            }
        }
    }

    /// Small font used only for the gauge's numeric label, so the digits fit
    /// the smaller rectangle. Loaded once and reused like the other Xft fonts.
    fn battery_digits_font(&mut self) -> *mut XftFont {
        if self.battery_font.is_null() {
            let name = CString::new("Iosevka:style=Heavy:size=9").unwrap_or_default();
            unsafe {
                self.battery_font = XftFontOpenName(self.dpy, self.screen, name.as_ptr());
            }
        }
        self.battery_font
    }

    fn battery_label_width(&mut self, label: &str) -> i32 {
        let font = self.battery_digits_font();
        if font.is_null() {
            return 0;
        }
        let mut ext: XGlyphInfo = unsafe { std::mem::zeroed() };
        unsafe {
            XftTextExtentsUtf8(
                self.dpy,
                font,
                label.as_ptr(),
                label.len() as c_int,
                &mut ext,
            );
        }
        ext.xOff as i32
    }

    /// Draws the digits with the small font; falls back to the bar font only
    /// if the font could not be loaded.
    fn battery_label(&mut self, m: &Metrics, x: i32, y: i32, h: i32, label: &str, color: [f32; 4]) {
        let font = self.battery_digits_font();
        if font.is_null() {
            self.text_transparent(m, x, y, m.text_width(label), h, 0, label, color);
            return;
        }
        let clr = self.color(color);
        let baseline = unsafe { y + (h - (*font).height) / 2 + (*font).ascent };
        unsafe {
            XftDrawStringUtf8(
                self.xft_draw,
                &clr,
                font,
                x,
                baseline,
                label.as_ptr(),
                label.len() as c_int,
            );
        }
    }

    fn pack_osd_pixel(r: u8, g: u8, b: u8, a: u8) -> u32 {
        let r = (r as u32 * a as u32 / 255) << 16;
        let g = (g as u32 * a as u32 / 255) << 8;
        let b = b as u32 * a as u32 / 255;
        (a as u32) << 24 | r | g | b
    }

    /// Composite a freshly rasterized ARGB sprite into the offscreen drawable.
    fn present_argb(&mut self, pixels: &[u32], w: u32, h: u32, x: i32, y: i32) {
        if w == 0 || h == 0 {
            return;
        }
        if let Some((pixmap, picture)) = self.argb_picture(pixels, w, h) {
            self.pic(x, y, w, h, picture);
            unsafe {
                xrender::XRenderFreePicture(self.dpy, picture);
                xlib::XFreePixmap(self.dpy, pixmap);
            }
        }
    }

    /// Rounded fill with the SVG's horizontal `#B8FFC5` to `#87B990` gradient.
    fn osd_fill_pixels(w: u32, h: u32, radius: f32) -> Vec<u32> {
        let mut pixels = vec![0u32; (w * h) as usize];
        let span = (w - 1).max(1) as f32;
        for py in 0..h {
            for px in 0..w {
                let cov = crate::clipboard::rounded_coverage(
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
                pixels[(py * w + px) as usize] = Self::pack_osd_pixel(r, g, b, a);
            }
        }
        pixels
    }

    fn osd_point_in_poly(x: f32, y: f32, pts: &[(f32, f32)]) -> bool {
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

    /// Analytic coverage for the two vector icons. Coordinates are normalized
    /// to a square so brightness and every volume level share one exact size.
    fn osd_icon_hit(brightness: bool, value: i32, muted: bool, x: f32, y: f32) -> bool {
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
        if Self::osd_point_in_poly(x, y, &SPEAKER) {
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
    fn osd_icon_pixels(brightness: bool, value: i32, muted: bool, size: u32) -> Vec<u32> {
        let mut pixels = vec![0u32; (size * size) as usize];
        for py in 0..size {
            for px in 0..size {
                let mut hits = 0u32;
                for sy in 0..2 {
                    for sx in 0..2 {
                        let x = (px as f32 + (sx as f32 + 0.5) / 2.0) / size as f32;
                        let y = (py as f32 + (sy as f32 + 0.5) / 2.0) / size as f32;
                        if Self::osd_icon_hit(brightness, value, muted, x, y) {
                            hits += 1;
                        }
                    }
                }
                if hits != 0 {
                    let a = (hits * 255 / 4) as u8;
                    pixels[(py * size + px) as usize] =
                        Self::pack_osd_pixel(0xB8, 0xFF, 0xC5, a);
                }
            }
        }
        pixels
    }

    /// Paints an antialiased battery gauge: rounded body, level fill,
    /// semicircular terminal, percentage and an optional charge bolt. The
    /// raster is cached as an XRender picture and only rebuilt on state change.
    #[allow(clippy::too_many_arguments)]
    fn battery(
        &mut self,
        m: &Metrics,
        x: i32,
        y: i32,
        h: i32,
        gauge: crate::status::BatteryGauge,
        fg: [f32; 4],
        bg: [f32; 4],
    ) {
        let bh = crate::status::battery_height(h);
        let by = y + (h - bh) / 2;
        let w = crate::status::battery_width(h);
        let percent = gauge.percent.clamp(0, 100);
        let body_x = x + (w / 51).max(1);
        let body_w = (w * 44) / 51;

        // Center the number, or the bolt + number as one group, in the body.
        let label = percent.to_string();
        let label_w = self.battery_label_width(&label);
        let bolt_w = (body_w * 11 / 44).max(3);
        let gap = if gauge.charging { 1 } else { 0 };
        let group_w = if gauge.charging {
            bolt_w + gap + label_w
        } else {
            label_w
        };
        // The group is centered again; only the internal bolt-to-text gap is
        // widened when the bolt is present.
        let group_x = body_x + (body_w - group_w).max(0) / 2;
        let bolt_px = if gauge.charging { group_x } else { body_x };
        let bolt_x = 1.0 + (bolt_px - x) as f64 * 44.0 / body_w as f64;
        let label_x = group_x + if gauge.charging { bolt_w + gap } else { 0 };
        let fill_w = body_w * percent / 100;

        let key = BatteryKey {
            percent,
            charging: gauge.charging,
            bolt_x: bolt_x.round() as i32,
            fg: color_key(fg),
            bg: color_key(bg),
            w: w as u32,
            h: bh as u32,
        };
        let cached = self
            .battery
            .as_ref()
            .filter(|cached| cached.key == key)
            .map(|cached| cached.picture);
        let picture = if let Some(picture) = cached {
            picture
        } else {
            let pixels = battery_pixels(gauge, w as u32, bh as u32, fg, bg, bolt_x);
            match self.argb_picture(&pixels, w as u32, bh as u32) {
                Some((pixmap, picture)) => {
                    if let Some(old) = self.battery.take() {
                        unsafe {
                            if old.picture != 0 {
                                xrender::XRenderFreePicture(self.dpy, old.picture);
                            }
                            xlib::XFreePixmap(self.dpy, old.pixmap);
                        }
                    }
                    self.battery = Some(CachedBattery { key, pixmap, picture });
                    picture
                }
                None => 0,
            }
        };

        if picture != 0 {
            self.pic(x, by, w as u32, bh as u32, picture);
        } else {
            // Without XRender still show the state, just without smooth edges.
            self.rect(body_x, by, body_w, bh, fg);
            self.rect(body_x, by, fill_w, bh, fg);
            self.rect(
                body_x + body_w + 1,
                by + bh / 3,
                w - body_w - 1,
                bh / 3,
                fg,
            );
        }

        // One constant color for the digits, independent of the fill level.
        self.battery_label(m, label_x, by, bh, &label, bg);
    }

    /// The animated center visualizer's chrome: border and background only,
    /// emitted through the shared bar command model. The clock text is drawn
    /// into a separate window on top of it.
    pub fn clock_bar(&mut self, w: i32, _focused: bool) {
        let bh = self.h as i32;
        let cmds = crate::ui::bar::clock_bar_commands(w, bh);
        if let Err(err) = self.execute_commands_inner(None, &cmds) {
            eprintln!("rwm: clock bar adapter: {err}");
        }
    }

    /// The opaque fallback for the fixed text clock, used when the server has
    /// no ARGB visual. The window sits on top of the wider visualizer; at any
    /// edge that continues into the visualizer the divider is painted with the
    /// bar colour so the two windows read as one continuous bar instead of two
    /// boxes. With an ARGB visual `clock_text_overlay` is used instead.
    pub fn clock_text(
        &mut self,
        m: &Metrics,
        w: i32,
        clock: &str,
        _focused: bool,
        edge_left: bool,
        edge_right: bool,
    ) {
        let bh = self.h as i32;
        let bh_n = bh - BORDERPX * 2;
        let tcw = m.text_width(clock) + 2 * CLOCKPAD;
        let x = ((w - tcw) / 2).max(0);
        let scheme = scheme_title();
        let (ty, th) = (BORDERPX + VERTPADBAR / 2, bh - VERTPADBAR);
        self.rect(0, 0, w, bh, col(CLRBORDER));
        self.rect(0, BORDERPX, w, bh_n, scheme.bg);
        if !edge_left {
            self.rect(0, 0, BORDERPX, bh, scheme.bg);
        }
        if !edge_right {
            self.rect(w - BORDERPX, 0, BORDERPX, bh, scheme.bg);
        }
        let picture = self.clock_text_picture(m, clock, tcw, th, scheme);
        if picture != 0 {
            self.clear_clip();
            self.pic(x, ty, tcw as u32, th as u32, picture);
        } else {
            self.text(m, x, ty, tcw, th, CLOCKPAD, clock, scheme);
        }
    }

    /// The clock text with a fully transparent background, for the
    /// `dwm-clock-ex` overlay window. Callers must use an ARGB drawing context
    /// (`Drw::with_visual`); the visualizer window behind supplies the bar
    /// background and border, so only the glyphs are painted here.
    pub fn clock_text_overlay(&mut self, m: &Metrics, w: i32, clock: &str, _focused: bool) {
        self.clear();
        let tcw = m.text_width(clock) + 2 * CLOCKPAD;
        let x = ((w - tcw) / 2).max(0);
        let scheme = scheme_title();
        let (ty, th) = (BORDERPX + VERTPADBAR / 2, self.h as i32 - VERTPADBAR);
        self.clear_clip();
        self.text_transparent(m, x, ty, tcw, th, CLOCKPAD, clock, scheme.fg);
    }

    /// Volume/brightness OSD drawn into the center bar window.
    /// Design: dark pill, green track, green fill, icon left, percentage right.
    pub fn osd(
        &mut self,
        m: &Metrics,
        w: i32,
        h: i32,
        brightness: bool,
        value: i32,
        fill_pct: f32,
        muted: bool,
    ) {
        let value = value.max(0);
        let fill_pct = fill_pct.clamp(0.0, 100.0);
        let bg = col(0x2E383F);
        // Half-opacity green over the dark pill, matching the SVG's track.
        let track: [f32; 4] = [
            (0x87 as f32 / 255.0 * 0.5 + 0x2E as f32 / 255.0 * 0.5),
            (0xC2 as f32 / 255.0 * 0.5 + 0x38 as f32 / 255.0 * 0.5),
            (0x91 as f32 / 255.0 * 0.5 + 0x3F as f32 / 255.0 * 0.5),
            1.0,
        ];
        let text_col = col(0xB8FFC5);

        // The reference is a dark pill with the track inset and the icon and
        // percentage outside it, on the dark background.
        let outer_r = h / 2;
        self.fill_rounded_rect(0, 0, w, h, outer_r, bg);

        let icon_size = ((h as f32 * 0.42).round() as i32).max(1);
        let percent_text = format!("{}%", value);
        // Reserve "100%" width so the track stays the same size at every value.
        let percent_slot = m.text_width("100%");
        // Inner gaps use `pad`; the two outer edges use twice that, so the
        // icon and percentage sit a little further inside the pill.
        let pad = (h / 8).max(4);
        let edge = 2 * pad;
        let icon_x = edge;
        let track_x = icon_x + icon_size + pad;
        let track_w = (w - icon_size - percent_slot - 6 * pad).max(1);
        let track_h = ((h as f32 * 0.48).round() as i32).max(1);
        let track_y = (h - track_h) / 2;
        let radius = track_h / 2;
        // Right-align the number inside the fixed slot so "5%" and "100%"
        // don't make the label look like it's shifting the layout.
        let percent_x = track_x + track_w + pad + (percent_slot - m.text_width(&percent_text));

        self.fill_rounded_rect(track_x, track_y, track_w, track_h, radius, track);

        let fill_w = ((track_w as f32) * (fill_pct / 100.0)).round() as i32;
        if fill_w > 0 {
            let gradient = Self::osd_fill_pixels(
                fill_w as u32,
                track_h.max(1) as u32,
                radius as f32,
            );
            self.clear_clip();
            self.present_argb(&gradient, fill_w as u32, track_h as u32, track_x, track_y);
        }

        // The icon and percentage are drawn as one fixed-size group so the
        // brightness icon and every volume state are exactly the same size.
        let icon_y = (h - icon_size) / 2;
        let icon_pixels = Self::osd_icon_pixels(
            brightness,
            value,
            muted,
            icon_size as u32,
        );
        self.clear_clip();
        self.present_argb(&icon_pixels, icon_size as u32, icon_size as u32, icon_x, icon_y);

        let percent_y = track_y;
        self.text_transparent(
            m,
            percent_x,
            percent_y,
            m.text_width(&percent_text),
            track_h,
            0,
            &percent_text,
            text_col,
        );
    }

    fn fill_rounded_rect(&mut self, x: i32, y: i32, w: i32, h: i32, radius: i32, c: [f32; 4]) {
        if w <= 0 || h <= 0 { return; }
        let r = radius.max(0).min(w / 2).min(h / 2);
        // Fallback/simple: center rect + two side rects + rounded corners via small rects.
        // For bar-sized elements this is enough and avoids extra pixmaps.
        // Middle
        self.rect(x + r, y, (w - 2 * r).max(0), h, c);
        // Left/right caps
        self.rect(x, y + r, r.max(0), (h - 2 * r).max(0), c);
        self.rect(x + w - r, y + r, r.max(0), (h - 2 * r).max(0), c);
        // Corners: approximate with coverage mask drawn as alpha pixels.
        // Draw corner pixels using argb picture.
        let size = r as u32;
        if size == 0 { return; }
        let mut pixels = vec![0u32; (size * size) as usize];
        let (cr, cg, cb, ca) = ((c[0]*255.0) as u32, (c[1]*255.0) as u32, (c[2]*255.0) as u32, (c[3]*255.0) as u32);
        for py in 0..size {
            for px in 0..size {
                // distance from corner circle center
                let dx = (r as f64 - (px as f64 + 0.5)).max(0.0);
                let dy = (r as f64 - (py as f64 + 0.5)).max(0.0);
                let dist = (dx*dx + dy*dy).sqrt();
                let cov = (r as f64 + 0.5 - dist).clamp(0.0, 1.0);
                let a = ((ca as f64) * cov).round() as u32;
                let pr = ((cr * a) / 255).min(255);
                let pg = ((cg * a) / 255).min(255);
                let pb = ((cb * a) / 255).min(255);
                pixels[(py * size + px) as usize] = (a << 24) | (pr << 16) | (pg << 8) | pb;
            }
        }
        if let Some((pm, pic)) = self.argb_picture(&pixels, size, size) {
            // top-left
            self.pic(x, y, size, size, pic);
            // top-right (mirror horizontally)
            let mut tr = pixels.clone();
            for py in 0..size as usize { tr[py*size as usize..(py+1)*size as usize].reverse(); }
            if let Some((pm2, pic2)) = self.argb_picture(&tr, size, size) {
                self.pic(x + w - r, y, size, size, pic2);
                unsafe { xrender::XRenderFreePicture(self.dpy, pic2); xlib::XFreePixmap(self.dpy, pm2); }
            }
            // bottom-left
            let mut bl = pixels.clone();
            bl.reverse();
            // reverse rows
            let mut bl2 = vec![0u32; pixels.len()];
            for py in 0..size as usize {
                let src = (size as usize - 1 - py) * size as usize;
                bl2[py*size as usize..(py+1)*size as usize].copy_from_slice(&pixels[src..src+size as usize]);
            }
            if let Some((pm3, pic3)) = self.argb_picture(&bl2, size, size) {
                self.pic(x, y + h - r, size, size, pic3);
                unsafe { xrender::XRenderFreePicture(self.dpy, pic3); xlib::XFreePixmap(self.dpy, pm3); }
            }
            // bottom-right
            let mut br = bl2.clone();
            for py in 0..size as usize { br[py*size as usize..(py+1)*size as usize].reverse(); }
            if let Some((pm4, pic4)) = self.argb_picture(&br, size, size) {
                self.pic(x + w - r, y + h - r, size, size, pic4);
                unsafe { xrender::XRenderFreePicture(self.dpy, pic4); xlib::XFreePixmap(self.dpy, pm4); }
            }
            unsafe { xrender::XRenderFreePicture(self.dpy, pic); xlib::XFreePixmap(self.dpy, pm); }
        } else {
            // fallback square corners
            self.rect(x, y, r, r, c);
            self.rect(x + w - r, y, r, r, c);
            self.rect(x, y + h - r, r, r, c);
            self.rect(x + w - r, y + h - r, r, r, c);
        }
    }

    /// Returns the cached clock-text picture for this key, rasterizing it first
    /// if needed. Returns 0 when the picture cannot be created, so the caller
    /// falls back to drawing the text directly.
    fn clock_text_picture(
        &mut self,
        m: &Metrics,
        text: &str,
        w: i32,
        h: i32,
        s: Scheme,
    ) -> Picture {
        let key = ClockTextKey {
            text: text.to_owned(),
            w,
            h,
        };
        if let Some(cached) = self.clock_text.as_ref().filter(|c| c.key == key) {
            return cached.picture;
        }
        if w <= 0 || h <= 0 || self.visual.is_null() {
            return 0;
        }
        let (pixmap, picture, xft_draw) = unsafe {
            let pixmap = xlib::XCreatePixmap(self.dpy, self.root, w as u32, h as u32, self.depth);
            let format = xrender::XRenderFindVisualFormat(self.dpy, self.visual);
            let picture = if format.is_null() {
                0
            } else {
                xrender::XRenderCreatePicture(self.dpy, pixmap, format, 0, ptr::null())
            };
            let xft_draw = XftDrawCreate(self.dpy, pixmap, self.visual, self.colormap);
            (pixmap, picture, xft_draw)
        };
        if picture == 0 || xft_draw.is_null() {
            unsafe {
                if picture != 0 {
                    xrender::XRenderFreePicture(self.dpy, picture);
                }
                if !xft_draw.is_null() {
                    x11::xft::XftDrawDestroy(xft_draw);
                }
                xlib::XFreePixmap(self.dpy, pixmap);
            }
            return 0;
        }

        let ops = m.text_ops(0, 0, w, h, CLOCKPAD, text);
        let (drawable, target, xft) = (self.drawable, self.picture, self.xft_draw);
        self.drawable = pixmap;
        self.picture = picture;
        self.xft_draw = xft_draw;
        self.draw_ops(m, &ops, s.fg, Some(s.bg));
        self.drawable = drawable;
        self.picture = target;
        self.xft_draw = xft;
        unsafe {
            x11::xft::XftDrawDestroy(xft_draw);
        }

        if let Some(old) = self.clock_text.take() {
            self.free_clock_text(old);
        }
        self.clock_text = Some(CachedClockText {
            key,
            pixmap,
            picture,
        });
        picture
    }

    fn free_clock_text(&self, cached: CachedClockText) {
        unsafe {
            if cached.picture != 0 {
                xrender::XRenderFreePicture(self.dpy, cached.picture);
            }
            xlib::XFreePixmap(self.dpy, cached.pixmap);
        }
    }

    /// The two-row MPRIS panel. Cover art stays visible behind the controls
    /// and status row when a player provides it; without artwork the panel
    /// falls back to the normal bar colors and cell backgrounds.
    #[allow(clippy::too_many_arguments)]
    pub fn mpris_panel(
        &mut self,
        m: &Metrics,
        w: i32,
        status: &Status,
        player: &crate::mpris::Snapshot,
        scroll: u32,
        marker_hovered: bool,
    ) {
        let bh = (self.h as i32) / 2;
        let sbh = bh - BORDERPX * 2;
        let panel_h = self.h as i32;
        let norm = scheme_norm();
        self.rect(0, 0, w, panel_h, col(CLRBORDER));
        self.rect(0, BORDERPX, w, panel_h - BORDERPX * 2, norm.bg);
        let art = player
            .artwork
            .as_ref()
            .and_then(|art| self.artwork_picture(art, w as u32, panel_h as u32));
        let has_art = if let Some(pic) = art {
            self.pic(0, 0, w as u32, panel_h as u32, pic);
            self.gradient(0, 0, w as u32, panel_h as u32, norm.bg);
            true
        } else {
            false
        };

        let (slider_x, slider_w) = mpris_slider_span(w);
        let volume_x = slider_x + slider_w + 6;
        let previous_x = volume_x + 46;
        let next_x = previous_x + MPRIS_CONTROL_W;
        let control_y = bh + 4;
        let control_h = (bh - 8).max(1);
        let fg = scheme_title().fg;
        let cell = Scheme { fg, bg: norm.bg };
        let playback = if player.playing { "" } else { "" };
        for (x, text) in [(10, playback), (previous_x, ""), (next_x, "")] {
            if has_art {
                self.text_transparent(m, x, control_y, 28, control_h, 0, text, fg);
            } else {
                self.text(m, x, control_y, 28, control_h, 0, text, cell);
            }
        }

        let track_y = bh + bh / 2 - 2;
        let fill_w =
            (slider_w as f32 * crate::mpris::volume_position(player.volume)).round() as i32;
        let knob_w = crate::bar::mpris_knob(w, bh, player.volume, marker_hovered).2;
        if has_art {
            let mut empty = col(0xA6DA95);
            empty[3] = 0.55;
            self.rect_alpha(slider_x, track_y, slider_w, 4, empty);
        } else {
            self.rect(slider_x, track_y, slider_w, 4, col(0x282737));
        }
        self.rect(slider_x, track_y, fill_w, 4, col(0xa6e3a1));
        self.rect(slider_x + fill_w, track_y + 1, knob_w / 2, 2, col(0xb8e9b4));
        let volume = format!("{}%", (player.volume * 100.0).round() as u32);
        if has_art {
            self.text_transparent(m, volume_x, control_y, 38, control_h, 0, &volume, fg);
        } else {
            self.text(m, volume_x, control_y, 38, control_h, 0, &volume, cell);
        }

        let y = BORDERPX + VERTPADBAR / 2;
        self.paint_runs(
            m,
            &status.runs(),
            y,
            sbh - VERTPADBAR,
            scroll,
            // Position is interpolated locally between MPRIS signals. The
            // snapshot's `progress` is only the value from the last D-Bus
            // read, so using it here leaves the expanded panel's background
            // stuck until the player emits another property change.
            player.current_progress(),
            has_art,
        );
    }

    /// Shared status token painter for the right bar and the MPRIS panel.
    #[allow(clippy::too_many_arguments)]
    fn status_contents(
        &mut self,
        m: &Metrics,
        w: i32,
        bh: i32,
        _canvas_h: i32,
        text: &str,
        scroll: u32,
        progress: Option<f32>,
        expanded: bool,
    ) {
        let sbh = bh - BORDERPX * 2;
        let norm = scheme_norm();
        if !expanded {
            self.rect(0, BORDERPX, w, sbh, norm.bg);
        }
        let mut x = HORIZPADBAR / 2;
        let y = BORDERPX + VERTPADBAR / 2;
        let content_h = sbh - VERTPADBAR;
        let mut fg = norm.fg;
        let mut bg = norm.bg;
        let mut has_bg = false;

        for token in crate::status::parse_status(text) {
            match token {
                StatusToken::Text(s) => {
                    if !s.is_empty() {
                        let tw = m.text_width(&s);
                        let cell_bg = if has_bg {
                            bg
                        } else if expanded {
                            [0.0; 4]
                        } else {
                            norm.bg
                        };
                        if cell_bg == [0.0; 4] {
                            self.text_transparent(m, x, y, tw, content_h, 0, &s, fg);
                        } else {
                            self.text(m, x, y, tw, content_h, 0, &s, Scheme { fg, bg: cell_bg });
                        }
                        x += tw;
                    }
                }
                StatusToken::ScrollText(s) => {
                    self.scroll_text(m, x, y, content_h, &s, fg, progress, scroll);
                    x += (m.text_width(&s) + 2 * MPRIS_SCROLL_PAD).clamp(1, MPRIS_WIDTH);
                }
                StatusToken::Fg(c) => fg = c,
                StatusToken::Bg(c) => {
                    bg = c;
                    has_bg = true;
                }
                StatusToken::Reset => {
                    fg = norm.fg;
                    bg = norm.bg;
                    has_bg = false;
                }
                StatusToken::Forward(f) => x += f,
                StatusToken::Rect(rx, ry, rw, rh) => {
                    self.rect(x + rx, y + ry, rw as i32, rh as i32, fg);
                }
            }
        }
    }

    /// Upload premultiplied `0xAARRGGBB` pixels into a 32-bit pixmap and wrap
    /// it in an XRender picture. Shared by MPRIS artwork and window icons.
    fn argb_picture(&self, pixels: &[u32], w: u32, h: u32) -> Option<(Pixmap, Picture)> {
        if pixels.len() < (w * h) as usize || w == 0 || h == 0 {
            return None;
        }
        unsafe {
            // XPutImage reads the buffer but needs a mutable pointer; keep the
            // copy local so the caller's cached icon data stays immutable.
            let mut data = pixels.to_vec();
            let mut img: XImage = std::mem::zeroed();
            img.width = w as c_int;
            img.height = h as c_int;
            img.format = ZPixmap;
            img.data = data.as_mut_ptr() as *mut c_char;
            img.byte_order = xlib::XImageByteOrder(self.dpy);
            img.bitmap_unit = xlib::XBitmapUnit(self.dpy);
            img.bitmap_bit_order = xlib::XBitmapBitOrder(self.dpy);
            img.bitmap_pad = 32;
            img.depth = 32;
            img.bytes_per_line = (w * 4) as c_int;
            img.bits_per_pixel = 32;
            // XInitImage only derives masks for some depths. Set the ARGB32
            // masks explicitly so the 0xAARRGGBB pixels are never sampled as
            // opaque black by the server.
            img.red_mask = 0x00ff0000;
            img.green_mask = 0x0000ff00;
            img.blue_mask = 0x000000ff;
            if xlib::XInitImage(&mut img) == 0 {
                return None;
            }
            let pixmap = xlib::XCreatePixmap(self.dpy, self.root, w, h, 32);
            let gc = xlib::XCreateGC(self.dpy, pixmap, 0, ptr::null_mut());
            xlib::XPutImage(self.dpy, pixmap, gc, &mut img, 0, 0, 0, 0, w, h);
            xlib::XFreeGC(self.dpy, gc);
            let format = xrender::XRenderFindStandardFormat(self.dpy, xrender::PictStandardARGB32);
            if format.is_null() {
                xlib::XFreePixmap(self.dpy, pixmap);
                return None;
            }
            let picture = xrender::XRenderCreatePicture(self.dpy, pixmap, format, 0, ptr::null());
            if picture == 0 {
                xlib::XFreePixmap(self.dpy, pixmap);
                return None;
            }
            Some((pixmap, picture))
        }
    }

    /// Cover-scale artwork into an ARGB32 pixmap and cache the XRender picture.
    fn artwork_picture(
        &mut self,
        art: &std::sync::Arc<crate::mpris::Artwork>,
        w: u32,
        h: u32,
    ) -> Option<Picture> {
        if let Some(cached) = &self.artwork
            && std::sync::Arc::ptr_eq(&cached.art, art)
            && cached.w == w
            && cached.h == h
        {
            return Some(cached.picture);
        }
        let pixels = cover_pixels(art, w, h)?;
        let (pixmap, picture) = self.argb_picture(&pixels, w, h)?;
        if let Some(old) = self.artwork.take() {
            unsafe {
                if old.picture != 0 {
                    xrender::XRenderFreePicture(self.dpy, old.picture);
                }
                xlib::XFreePixmap(self.dpy, old.pixmap);
            }
        }
        self.artwork = Some(CachedArtwork {
            art: art.clone(),
            w,
            h,
            pixmap,
            picture,
        });
        Some(picture)
    }

    /// The focused client's `_NET_WM_ICON` as an XRender picture. Small icons
    /// are cheap to upload, and `id` changes only when the property changes.
    fn client_icon_picture(&mut self, icon: &crate::icon::ClientIcon) -> Option<Picture> {
        if let Some(cached) = &self.client_icon
            && cached.id == icon.id
            && cached.w == icon.width
            && cached.h == icon.height
        {
            return Some(cached.picture);
        }
        let (pixmap, picture) = self.argb_picture(&icon.argb, icon.width, icon.height)?;
        if let Some(old) = self.client_icon.take() {
            unsafe {
                if old.picture != 0 {
                    xrender::XRenderFreePicture(self.dpy, old.picture);
                }
                xlib::XFreePixmap(self.dpy, old.pixmap);
            }
        }
        self.client_icon = Some(CachedClientIcon {
            id: icon.id,
            w: icon.width,
            h: icon.height,
            pixmap,
            picture,
        });
        Some(picture)
    }

    /// Upload a dock icon once and return its source picture. The picture is
    /// scaled at composite time, so a new magnification size does not create a
    /// new pixmap.
    pub fn dock_icon_picture(
        &mut self,
        id: u64,
        pixels: &[u32],
        w: u32,
        h: u32,
    ) -> Option<Picture> {
        if let Some(cached) = self.dock_icons.get(&id)
            && cached.w == w
            && cached.h == h
        {
            return Some(cached.picture);
        }
        let (pixmap, picture) = self.argb_picture(pixels, w, h)?;
        if let Some(old) = self.dock_icons.insert(
            id,
            CachedDockIcon {
                w,
                h,
                pixmap,
                picture,
            },
        ) {
            unsafe {
                if old.picture != 0 {
                    xrender::XRenderFreePicture(self.dpy, old.picture);
                }
                xlib::XFreePixmap(self.dpy, old.pixmap);
            }
        }
        Some(picture)
    }

    /// Composite a dock icon picture into the frame at an arbitrary size using
    /// XRender's bilinear filter. `opacity` dims iconified windows.
    pub fn draw_dock_icon(
        &self,
        source: Picture,
        source_w: u32,
        source_h: u32,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        opacity: f32,
    ) {
        if source == 0 || self.picture == 0 || w == 0 || h == 0 || source_w == 0 || source_h == 0 {
            return;
        }
        unsafe {
            let mut transform = xrender::XTransform {
                matrix: [[0; 3]; 3],
            };
            // The transform maps destination coordinates back into the source,
            // so a source sampled at its native size is scaled by src/dst.
            transform.matrix[0][0] = (source_w as f64 / w as f64 * 65536.0).round() as i32;
            transform.matrix[1][1] = (source_h as f64 / h as f64 * 65536.0).round() as i32;
            transform.matrix[2][2] = 65536;
            xrender::XRenderSetPictureTransform(self.dpy, source, &mut transform);
            let filter = b"good\0";
            xrender::XRenderSetPictureFilter(
                self.dpy,
                source,
                filter.as_ptr() as *const c_char,
                ptr::null_mut(),
                0,
            );
            let mask = if opacity < 0.999 {
                let color = XRenderColor {
                    red: 0,
                    green: 0,
                    blue: 0,
                    alpha: u16color(opacity),
                };
                xrender::XRenderCreateSolidFill(self.dpy, &color)
            } else {
                0
            };
            xrender::XRenderComposite(
                self.dpy,
                xrender::PictOpOver,
                source,
                mask,
                self.picture,
                0,
                0,
                0,
                0,
                x,
                y,
                w,
                h,
            );
            if mask != 0 {
                xrender::XRenderFreePicture(self.dpy, mask);
            }
        }
    }

    /// Drop source pictures no dock item references anymore. Without this,
    /// every `_NET_WM_ICON` update would leak one pixmap per window.
    pub fn retain_dock_icons(&mut self, keep: &HashSet<u64>) {
        let stale: Vec<u64> = self
            .dock_icons
            .keys()
            .copied()
            .filter(|id| !keep.contains(id))
            .collect();
        for id in stale {
            if let Some(old) = self.dock_icons.remove(&id) {
                unsafe {
                    if old.picture != 0 {
                        xrender::XRenderFreePicture(self.dpy, old.picture);
                    }
                    xlib::XFreePixmap(self.dpy, old.pixmap);
                }
            }
        }
    }
}

/// Wrap an RGBA byte slice as an `image` buffer without copying the pixels.
fn rgba_image(pixels: &[u8], w: u32, h: u32) -> image::RgbaImage {
    image::RgbaImage::from_fn(w, h, |x, y| {
        let i = (y * w + x) as usize * 4;
        image::Rgba([pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]])
    })
}

/// Cover-fit the artwork into the panel. Covers narrower than the panel are
/// first enlarged to the panel width with Lanczos3, preserving their aspect,
/// so a low-resolution thumbnail fills the field instead of being sampled as
/// a tiny centre strip. The crop then matches the panel aspect before the
/// final resize.
fn cover_pixels(art: &crate::mpris::Artwork, w: u32, h: u32) -> Option<Vec<u32>> {
    let (mut sw, mut sh) = (art.width as u32, art.height as u32);
    if sw == 0 || sh == 0 || w == 0 || h == 0 {
        return None;
    }
    if art.rgba.len() < sw as usize * sh as usize * 4 {
        return None;
    }
    let upscaled;
    let pixels: &[u8] = if sw < w {
        let scale = w as f64 / sw as f64;
        let new_h = (sh as f64 * scale).round().max(1.0) as u32;
        let source = rgba_image(&art.rgba, sw, sh);
        upscaled = resize(&source, w, new_h, FilterType::Lanczos3).into_raw();
        (sw, sh) = (w, new_h);
        &upscaled
    } else {
        &art.rgba
    };
    let aspect = w as f64 / h as f64;
    let (cw, ch) = if sw as f64 > sh as f64 * aspect {
        (((sh as f64 * aspect).round() as u32).clamp(1, sw), sh)
    } else {
        (sw, ((sw as f64 / aspect).round() as u32).clamp(1, sh))
    };
    let (x0, y0) = ((sw - cw) / 2, (sh - ch) / 2);
    let cropped = image::RgbaImage::from_fn(cw, ch, |x, y| {
        let i = ((y + y0) * sw + x + x0) as usize * 4;
        image::Rgba([pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]])
    });
    let scaled = if cw == w && ch == h {
        cropped
    } else {
        resize(&cropped, w, h, FilterType::Lanczos3)
    };
    Some(
        scaled
            .into_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                u32::from(p[3]) << 24
                    | u32::from(p[0]) << 16
                    | u32::from(p[1]) << 8
                    | u32::from(p[2])
            })
            .collect(),
    )
}

impl Drop for Drw {
    fn drop(&mut self) {
        unsafe {
            if let Some(art) = self.artwork.take() {
                if art.picture != 0 {
                    xrender::XRenderFreePicture(self.dpy, art.picture);
                }
                xlib::XFreePixmap(self.dpy, art.pixmap);
            }
            if let Some(icon) = self.client_icon.take() {
                if icon.picture != 0 {
                    xrender::XRenderFreePicture(self.dpy, icon.picture);
                }
                xlib::XFreePixmap(self.dpy, icon.pixmap);
            }
            for icon in self.dock_icons.drain() {
                if icon.1.picture != 0 {
                    xrender::XRenderFreePicture(self.dpy, icon.1.picture);
                }
                xlib::XFreePixmap(self.dpy, icon.1.pixmap);
            }
            if let Some(clock) = self.clock_text.take() {
                self.free_clock_text(clock);
            }
            if let Some(battery) = self.battery.take() {
                if battery.picture != 0 {
                    xrender::XRenderFreePicture(self.dpy, battery.picture);
                }
                xlib::XFreePixmap(self.dpy, battery.pixmap);
            }
            if !self.battery_font.is_null() {
                x11::xft::XftFontClose(self.dpy, self.battery_font);
            }
            if self.picture != 0 {
                xrender::XRenderFreePicture(self.dpy, self.picture);
            }
            if !self.xft_draw.is_null() {
                XftDrawDestroy(self.xft_draw);
            }
            xlib::XFreePixmap(self.dpy, self.drawable);
            xlib::XFreeGC(self.dpy, self.gc);
            for clr in self.colors.values() {
                XftColorFree(
                    self.dpy,
                    self.visual,
                    self.colormap,
                    clr as *const _ as *mut XftColor,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_pixels_antialias_corners_and_fill_boundary() {
        let fg = col(0x96cdfb);
        let bg = col(0x1e1d2d);
        let pixels = battery_pixels(
            crate::status::BatteryGauge {
                percent: 50,
                charging: false,
            },
            51,
            25,
            fg,
            bg,
            8.0,
        );
        let alpha = |x: usize, y: usize| -> u32 { pixels[y * 51 + x] >> 24 };
        assert_eq!(alpha(10, 12), 255); // filled part
        assert_eq!(alpha(35, 12), 128); // unfilled half at 0.5 opacity
        let corner = alpha(7, 0);
        assert!(corner > 0 && corner < 255, "corner should be smooth, got {corner}");
    }

    #[test]
    fn battery_nub_is_a_right_semicircle() {
        assert!(battery_nub_inside(48.5, 12.5)); // near the centre line
        assert!(!battery_nub_inside(48.5, 4.5)); // outside the circle above
        assert!(!battery_nub_inside(44.5, 12.5)); // left of the body edge
    }

    #[test]
    fn cover_pixels_scales_native_art_once_to_panel_size() {
        let mut rgba = Vec::with_capacity(336 * 188 * 4);
        for _ in 0..336 * 188 {
            rgba.extend_from_slice(&[40, 80, 120, 255]);
        }
        let art = crate::mpris::Artwork {
            rgba,
            width: 336,
            height: 188,
        };
        let pixels = cover_pixels(&art, 600, 60).expect("cover pixels");
        assert_eq!(pixels.len(), 600 * 60);
        assert!(pixels.iter().all(|&p| p == 0xff28_5078));
    }

    #[test]
    fn cover_pixels_upscales_low_res_cover_to_panel_width() {
        let mut rgba = Vec::with_capacity(64 * 64 * 4);
        for _ in 0..64 * 64 {
            rgba.extend_from_slice(&[200, 100, 50, 255]);
        }
        let art = crate::mpris::Artwork {
            rgba,
            width: 64,
            height: 64,
        };
        let pixels = cover_pixels(&art, 394, 76).expect("cover pixels");
        assert_eq!(pixels.len(), 394 * 76);
        assert!(pixels.iter().all(|&p| p == 0xffc8_6432));
    }

    #[test]
    fn cover_pixels_rejects_short_pixel_buffers() {
        let art = crate::mpris::Artwork {
            rgba: vec![0; 4],
            width: 8,
            height: 8,
        };
        assert!(cover_pixels(&art, 60, 60).is_none());
    }
}
