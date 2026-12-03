//! Clipboard history strip drawn in the shared center clock window.
//!
//! Super+V turns the clock bar into a 357x107 ARGB card strip. The newest copy
//! appears at the left, a copy containing both an image and text becomes two
//! adjacent cards, and clicking a card only takes ownership of `CLIPBOARD`.
//! No synthetic key event is sent to the focused application.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::bar::{scheme_norm, scheme_title};
use serde::{Deserialize, Serialize};
use x11::xlib::{self, Visual};
use x11rb::connection::Connection;
use x11rb::protocol::xfixes::{
    ConnectionExt as XfixesConnectionExt, SelectionNotifyEvent as XfixesSelectionNotifyEvent,
};
use x11rb::protocol::xproto::{
    self, Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as XprotoConnectionExt,
    CreateWindowAux, EventMask, PropMode, Property, PropertyNotifyEvent, SelectionClearEvent,
    SelectionNotifyEvent, SelectionRequestEvent, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use crate::bar::Metrics;
use crate::config;
use crate::drw::Drw;
use crate::finder;
use crate::finder_search::{Candidate, SearchEngine};
use crate::gl::{Bloom, CompatGl, EglSurface, GlFont, compat as gl_compat};
use ::gl;
use gl::types::{GLint, GLsizei, GLuint};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

/// An `eventfd` in non-blocking mode. Capture workers write one token after
/// sending their result; the WM adds it to its `poll(2)` set, so a finished
/// copy is integrated immediately instead of after a fixed 16 ms tick.
fn capture_wake_fd() -> Option<Arc<OwnedFd>> {
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    (fd >= 0).then(|| Arc::new(unsafe { OwnedFd::from_raw_fd(fd) }))
}

/// Signals the WM from a capture worker. The eventfd counter never needs to be
/// more than one, so an `EAGAIN` from a full counter is harmless.
fn signal_capture_wake(wake: Option<&OwnedFd>) {
    let Some(wake) = wake else {
        return;
    };
    let one: u64 = 1;
    unsafe {
        libc::write(
            wake.as_raw_fd(),
            (&one as *const u64).cast(),
            std::mem::size_of::<u64>(),
        );
    }
}

const CARET_BLINK: Duration = Duration::from_millis(500);
const MAX_CAPTURE_IMAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CAPTURE_TEXT_BYTES: usize = 1024 * 1024;
/// Long length is in 4-byte units, so this covers the 32 MiB image cap.
const MAX_PROPERTY_ELEMENTS: u32 = 8 * 1024 * 1024;
/// A capture that never receives every requested target is abandoned instead
/// of leaving a stale worker in flight.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(2);
/// Retry interval when a background history write is still running.
const SAVE_RETRY: Duration = Duration::from_millis(250);
/// Serve payloads above this size with the X INCR protocol. A single property
/// write that large makes the pasting app wait for the whole transfer before it
/// can read anything, and can force a BIG-REQUESTS round-trip inside the WM
/// event loop. Kept below the X11 256 KiB request limit.
const INCR_THRESHOLD: usize = 128 * 1024;
/// One INCR chunk; small enough to fit in a non-big X request.
const INCR_CHUNK: usize = 64 * 1024;
/// Drop a stalled INCR transfer so a vanished requestor cannot leak its data.
const OUTGOING_TIMEOUT: Duration = Duration::from_secs(30);
const IMAGE_CACHE_MAX: usize = 64;
const GPU_TEXTURE_CACHE_MAX: usize = 64;
const SURFACE_CACHE_MAX: usize = 128;
const TEXT_LAYOUT_CACHE_MAX: usize = 256;
/// Card text is static while a search animation runs, so rasterize each card's
/// glyphs into an offscreen texture once and scale/blur that texture. This
/// removes hundreds of per-glyph draw calls from every animation frame.
const TEXT_TEXTURE_CACHE_MAX: usize = 24;
const TEXT_PAD: i32 = 12;
const SHIFT_MASK: u16 = 1 << 0;
const CONTROL_MASK: u16 = 1 << 2;
const BUTTON1_MASK: u16 = 1 << 8;
// Keep the full 60px text area available for three lines in an 84px card.
const TEXT_LINE_GAP: i32 = 0;
const PANEL_EDGE: i32 = 16;
const CARD_EDGE: i32 = 8;
const CARD_GAP: i32 = 4;
const CARD_BORDER_PX: i32 = 1;
const HOVER_LIFT: f32 = 8.0;
const HOVER_ANIM_MS: u64 = 160;
const SEARCH_ANIM: Duration = Duration::from_millis(180);
const SEARCH_ALPHA_DELAY_MS: f32 = 50.0;
/// Text blur amount during a search transition. Finder uses 2.0; the strip is
/// wider and more text-dense, so it needs a little more to read as a blur.
const SEARCH_TEXT_BLUR: f32 = 4.0;
/// Finder's icon blur peak. Image cards keep this value instead of scaling
/// with the text blur, so raising the text blur does not turn thumbnails into
/// unrecognisable smears.
const SEARCH_IMAGE_BLUR: f32 = 24.0;
const CLIPBOARD_FONTS: [&str; 9] = [
    "Iosevka:style=Regular:size=9.5",
    "Hack Nerd Font Mono:style=Regular:size=9.5",
    "Sarasa Gothic SC:style=Regular:size=9.5",
    "Sarasa Gothic TC:style=Regular:size=9.5",
    "Sarasa Gothic J:style=Regular:size=9.5",
    "Sarasa Gothic K:style=Regular:size=9.5",
    "Noto Sans Thai:style=Regular:size=9.5",
    "Noto Sans Arabic:style=Regular:size=9.5",
    "Noto Sans Devanagari:style=Regular:size=9.5",
];
/// Cap on card text lines remembered for vertical scroll.
const CARD_MAX_LINES: usize = 256;

fn scheme_background_argb(scale: f32) -> u32 {
    let [r, g, b, a] = scheme_norm().bg;
    pack_premultiplied(
        (r.clamp(0.0, 1.0) * scale * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * scale * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * scale * 255.0).round() as u8,
        (a.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

/// The backing is half the panel colour at rest. During a search transition,
/// also fade its premultiplied opacity without changing that resting colour.
fn scheme_card_argb(opacity: f32) -> u32 {
    let [r, g, b, a] = scheme_norm().bg;
    pack_premultiplied(
        (r.clamp(0.0, 1.0) * 0.5 * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 0.5 * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 0.5 * 255.0).round() as u8,
        (a.clamp(0.0, 1.0) * opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

fn card_border_argb(selected: bool, opacity: f32) -> u32 {
    let color = if selected {
        config::COL_SEL_BORDER
    } else {
        config::COL_NORM_BORDER
    };
    pack_premultiplied(
        (color >> 16) as u8,
        (color >> 8) as u8,
        color as u8,
        (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

fn gpu_texture(pixels: &[u32], w: u32, h: u32) -> GLuint {
    if w == 0 || h == 0 || pixels.len() < (w as usize).saturating_mul(h as usize) {
        return 0;
    }
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for pixel in pixels.iter().take(w as usize * h as usize) {
        rgba.extend_from_slice(&[
            (pixel >> 16) as u8,
            (pixel >> 8) as u8,
            *pixel as u8,
            (pixel >> 24) as u8,
        ]);
    }
    let mut texture = 0;
    unsafe {
        gl::GenTextures(1, &mut texture);
        if texture == 0 {
            return 0;
        }
        gl::BindTexture(gl::TEXTURE_2D, texture);
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as GLint);
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as GLint);
        gl::TexParameteri(
            gl::TEXTURE_2D,
            gl::TEXTURE_WRAP_S,
            gl::CLAMP_TO_EDGE as GLint,
        );
        gl::TexParameteri(
            gl::TEXTURE_2D,
            gl::TEXTURE_WRAP_T,
            gl::CLAMP_TO_EDGE as GLint,
        );
        gl::TexImage2D(
            gl::TEXTURE_2D,
            0,
            gl::RGBA as GLint,
            w as GLsizei,
            h as GLsizei,
            0,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
            rgba.as_ptr().cast(),
        );
    }
    texture
}

fn gpu_texture_cached(
    cache: &mut HashMap<(u32, u32, u64), (GLuint, std::sync::Arc<Vec<u32>>)>,
    pixels: &std::sync::Arc<Vec<u32>>,
    w: u32,
    h: u32,
) -> GLuint {
    let key = (w, h, std::sync::Arc::as_ptr(pixels) as usize as u64);
    if let Some((texture, _)) = cache.get(&key) {
        return *texture;
    }
    if cache.len() >= GPU_TEXTURE_CACHE_MAX {
        let textures: Vec<_> = cache.values().map(|(texture, _)| *texture).collect();
        if !textures.is_empty() {
            unsafe { gl::DeleteTextures(textures.len() as GLsizei, textures.as_ptr()) };
        }
        cache.clear();
    }
    let texture = gpu_texture(pixels, w, h);
    if texture != 0 {
        // Retaining the source Arc prevents its address from being recycled
        // while the texture-cache key is live.
        cache.insert(key, (texture, std::sync::Arc::clone(pixels)));
    }
    texture
}

fn draw_gpu_texture(c: &CompatGl, texture: GLuint, x: i32, y: i32, w: i32, h: i32) {
    draw_gpu_texture_alpha(c, texture, x, y, w, h, 1.0);
}

/// Draw a premultiplied ARGB texture with a uniform opacity. Multiplying all
/// four channels keeps the texture premultiplied, so the same blend rule used
/// by [`draw_gpu_texture`] also fades it correctly.
fn draw_gpu_texture_alpha(
    c: &CompatGl,
    texture: GLuint,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    alpha: f32,
) {
    if texture == 0 || w <= 0 || h <= 0 || alpha <= 0.001 {
        return;
    }
    unsafe {
        gl::Enable(gl::TEXTURE_2D);
        gl::Enable(gl::BLEND);
        // All uploaded ARGB surfaces are premultiplied, matching XRender's
        // PictOpOver rule and preserving transparent image edges.
        gl::BlendFuncSeparate(
            gl::ONE,
            gl::ONE_MINUS_SRC_ALPHA,
            gl::ONE,
            gl::ONE_MINUS_SRC_ALPHA,
        );
        gl::BindTexture(gl::TEXTURE_2D, texture);
        let alpha = alpha.clamp(0.0, 1.0);
        c.color4f(alpha, alpha, alpha, alpha);
        c.begin(gl::QUADS);
        c.tex_coord2f(0.0, 0.0);
        c.vertex2f(x as f32, y as f32);
        c.tex_coord2f(1.0, 0.0);
        c.vertex2f((x + w) as f32, y as f32);
        c.tex_coord2f(1.0, 1.0);
        c.vertex2f((x + w) as f32, (y + h) as f32);
        c.tex_coord2f(0.0, 1.0);
        c.vertex2f(x as f32, (y + h) as f32);
        c.end();
        gl::Disable(gl::BLEND);
        gl::Disable(gl::TEXTURE_2D);
    }
}

/// Draw an FBO texture where OpenGL stored rows bottom-to-top. Flips V so the
/// cached card text is not rendered upside down.
fn draw_fbo_texture_alpha(
    c: &CompatGl,
    texture: GLuint,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    alpha: f32,
) {
    if texture == 0 || w <= 0 || h <= 0 || alpha <= 0.001 {
        return;
    }
    unsafe {
        gl::Enable(gl::TEXTURE_2D);
        gl::Enable(gl::BLEND);
        gl::BlendFuncSeparate(
            gl::ONE,
            gl::ONE_MINUS_SRC_ALPHA,
            gl::ONE,
            gl::ONE_MINUS_SRC_ALPHA,
        );
        gl::BindTexture(gl::TEXTURE_2D, texture);
        let alpha = alpha.clamp(0.0, 1.0);
        c.color4f(alpha, alpha, alpha, alpha);
        c.begin(gl::QUADS);
        c.tex_coord2f(0.0, 1.0);
        c.vertex2f(x as f32, y as f32);
        c.tex_coord2f(1.0, 1.0);
        c.vertex2f((x + w) as f32, y as f32);
        c.tex_coord2f(1.0, 0.0);
        c.vertex2f((x + w) as f32, (y + h) as f32);
        c.tex_coord2f(0.0, 0.0);
        c.vertex2f(x as f32, (y + h) as f32);
        c.end();
        gl::Disable(gl::BLEND);
        gl::Disable(gl::TEXTURE_2D);
    }
}

fn fade_panel_argb(pixels: &[u32], w: u32, h: u32) -> Vec<u32> {
    const ALPHAS: [f32; 12] = [
        1.0,
        1.0,
        0xfd70 as f32 / 65535.0,
        0xf851 as f32 / 65535.0,
        0xed70 as f32 / 65535.0,
        0xdeb8 as f32 / 65535.0,
        0xca3d as f32 / 65535.0,
        0xb0a3 as f32 / 65535.0,
        0x91ff as f32 / 65535.0,
        0x6df4 as f32 / 65535.0,
        0x451e as f32 / 65535.0,
        0.0,
    ];
    let mut faded = pixels.to_vec();
    for y in 0..h {
        let t = y as f32 / h.max(1) as f32;
        let scaled = t * 10.0;
        let lower = scaled.floor() as usize;
        let alpha = if lower >= 10 {
            ALPHAS[11]
        } else {
            let fraction = scaled - lower as f32;
            ALPHAS[lower + 1] + (ALPHAS[lower + 2] - ALPHAS[lower + 1]) * fraction
        };
        for x in 0..w {
            let index = (y * w + x) as usize;
            let pixel = faded[index];
            let scale =
                |shift: u32| ((((pixel >> shift) & 0xff) as f32 * alpha).round() as u32) << shift;
            faded[index] = scale(24) | scale(16) | scale(8) | scale(0);
        }
    }
    faded
}

#[derive(Clone, Copy, Debug)]
struct Atoms {
    clipboard: Atom,
    targets: Atom,
    timestamp: Atom,
    multiple: Atom,
    string: Atom,
    utf8_string: Atom,
    text_plain_utf8: Atom,
    text_plain_utf8_upper: Atom,
    text_uri_list: Atom,
    image_png: Atom,
    image_jpeg: Atom,
    image_bmp: Atom,
    image_gif: Atom,
    image_webp: Atom,
    incr: Atom,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredItem {
    id: String,
    created: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_h: Option<u32>,
}

#[derive(Clone, Debug)]
struct Item {
    id: String,
    created: u64,
    text: Option<String>,
    uri: Option<String>,
    image: Option<Arc<Vec<u8>>>,
    image_file: Option<String>,
    image_w: Option<u32>,
    image_h: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredIndex {
    items: Vec<StoredItem>,
}

/// Data read from the current CLIPBOARD owner by the capture worker.
struct CaptureResult {
    text: Option<Vec<u8>>,
    uri: Option<Vec<u8>>,
    image: Option<Vec<u8>>,
    image_w: Option<u32>,
    image_h: Option<u32>,
}

/// Large selection payload being streamed to a pasting client one chunk per
/// PropertyNotify, so the WM stays responsive during the hand-off.
struct OutgoingTransfer {
    requestor: Window,
    property: Atom,
    target: Atom,
    data: Vec<u8>,
    offset: usize,
    started: Instant,
    /// The WM's own event mask on the requestor before PROPERTY_CHANGE was
    /// added for this hand-off. Restored when the last stream finishes so a
    /// managed client keeps its enter/focus notifications.
    restore_mask: EventMask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputMode {
    Search,
    Navigate,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    x: i32,
    y: i32,
    offset: i32,
    moved: bool,
}

#[derive(Clone, Copy, Debug)]
enum ScrollbarDrag {
    Horizontal {
        grab_x: i32,
        start_offset: i32,
    },
    Vertical {
        grab_y: i32,
        start_scroll: f32,
        item: usize,
    },
}

#[derive(Clone, Copy, Debug)]
struct Card {
    item: usize,
    image: bool,
    x: i32,
    w: i32,
    /// Image content height inside the card; text cards use full card_h.
    image_h: i32,
}

#[derive(Clone, Copy, Debug)]
struct HoverAnimation {
    lift: f32,
    from: f32,
    target: f32,
    anchor: Instant,
}

impl HoverAnimation {
    fn idle() -> Self {
        Self {
            lift: 0.0,
            from: 0.0,
            target: 0.0,
            anchor: Instant::now(),
        }
    }

    fn advance(&mut self, now: Instant) -> bool {
        if (self.lift - self.target).abs() < 0.001 {
            self.lift = self.target;
            return false;
        }
        let progress = (now.saturating_duration_since(self.anchor).as_secs_f32()
            / (HOVER_ANIM_MS as f32 / 1000.0))
            .clamp(0.0, 1.0);
        let eased = progress * progress * (3.0 - 2.0 * progress);
        let previous = self.lift;
        self.lift = self.from + (self.target - self.from) * eased;
        if progress >= 1.0 {
            self.lift = self.target;
        }
        (self.lift - previous).abs() >= 0.001
    }
}

struct CardScrollAnimation {
    from: f32,
    started: Instant,
}

/// Text prepared for the GPU card layer. Layout is measured in unscaled card
/// coordinates; the animation matrix applies the same zoom Finder's rows use.
struct GpuCardText {
    item_id: String,
    lines: std::sync::Arc<Vec<String>>,
    scroll: i32,
    base_x: i32,
    base_top: i32,
    line_h: i32,
    font_h: i32,
    text_w: i32,
}

/// An offscreen card-text raster. The glyphs are baked once at the resting
/// card size; the search transition draws the texture through its scale and
/// bloom instead of re-submitting every glyph quad per frame.
struct TextTexture {
    texture: GLuint,
    framebuffer: GLuint,
}

/// Everything the GPU pass needs for one card, gathered before the GL context
/// is made current.
struct CardLayer {
    clip_left: i32,
    clip_top: i32,
    clip_w: i32,
    clip_h: i32,
    draw_x: i32,
    draw_y: i32,
    draw_w: i32,
    draw_h: i32,
    backing: std::sync::Arc<Vec<u32>>,
    border: std::sync::Arc<Vec<u32>>,
    image: Option<std::sync::Arc<Vec<u32>>>,
    text: Option<GpuCardText>,
    pose: SearchPose,
    card_w: i32,
    item_id: String,
    max_scroll: f32,
    card_scroll: f32,
    content_h: i32,
}

fn draw_scrollbar_gpu(
    c: &CompatGl,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    content: f32,
    visible: f32,
    offset: f32,
    alpha: f32,
    horizontal: bool,
) {
    if content <= visible || visible <= 0.0 || w <= 0 || h <= 0 || alpha <= 0.01 {
        return;
    }
    let thumb_alpha = (0.45 * alpha).clamp(0.0, 1.0);
    unsafe {
        gl::Enable(gl::BLEND);
        gl::BlendFuncSeparate(
            gl::ONE,
            gl::ONE_MINUS_SRC_ALPHA,
            gl::ONE,
            gl::ONE_MINUS_SRC_ALPHA,
        );
        // No background track: only draw the thumb.
        let (tx, ty, tw, th) = if horizontal {
            let thumb_w = ((visible / content) * w as f32).max(18.0).min(w as f32);
            let max_off = (content - visible).max(1.0);
            let thumb_x = x as f32 + (offset.clamp(0.0, max_off) / max_off) * (w as f32 - thumb_w);
            (thumb_x, y as f32, thumb_w, h as f32)
        } else {
            let thumb_h = ((visible / content) * h as f32).max(18.0).min(h as f32);
            let max_off = (content - visible).max(1.0);
            let thumb_y = y as f32 + (offset.clamp(0.0, max_off) / max_off) * (h as f32 - thumb_h);
            (x as f32, thumb_y, w as f32, thumb_h)
        };
        c.color4f(thumb_alpha, thumb_alpha, thumb_alpha, thumb_alpha);
        c.begin(gl::QUADS);
        c.vertex2f(tx, ty);
        c.vertex2f(tx + tw, ty);
        c.vertex2f(tx + tw, ty + th);
        c.vertex2f(tx, ty + th);
        c.end();
        gl::Disable(gl::BLEND);
    }
}

#[derive(Clone, Copy, Debug)]
struct SearchPose {
    x: f32,
    alpha: f32,
    scale_x: f32,
    scale_y: f32,
    blur: f32,
}

#[derive(Clone, Copy, Debug)]
struct SearchAnimation {
    card: Card,
    from: SearchPose,
    to: SearchPose,
    started: Instant,
    outgoing: bool,
}

impl SearchAnimation {
    fn pose(self, now: Instant) -> SearchPose {
        let progress = (now.saturating_duration_since(self.started).as_secs_f32()
            / SEARCH_ANIM.as_secs_f32())
        .clamp(0.0, 1.0);
        // Finder::filter_eval: cubic-out for the row movement, smoothstep for
        // scale/blur, and a delayed smoothstep for opacity. Keeping the exact
        // curve is what makes an outgoing card stay solid before it fades
        // instead of washing out during the first frames.
        let move_eased = 1.0 - (1.0 - progress).powi(3);
        let alpha_progress = ((progress * SEARCH_ANIM.as_secs_f32() * 1000.0
            - SEARCH_ALPHA_DELAY_MS)
            / (SEARCH_ANIM.as_secs_f32() * 1000.0 - SEARCH_ALPHA_DELAY_MS))
            .clamp(0.0, 1.0);
        let alpha_eased = alpha_progress * alpha_progress * (3.0 - 2.0 * alpha_progress);
        let eased = progress * progress * (3.0 - 2.0 * progress);
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        SearchPose {
            x: mix(self.from.x, self.to.x, move_eased),
            alpha: mix(self.from.alpha, self.to.alpha, alpha_eased),
            scale_x: mix(self.from.scale_x, self.to.scale_x, eased),
            scale_y: mix(self.from.scale_y, self.to.scale_y, eased),
            blur: mix(self.from.blur, self.to.blur, eased),
        }
    }
}

/// Owns the clipboard history and the hidden selection-owner window.
/// A freshly stored copy, handed to the notification bar as a popup.
pub struct ClipboardNotice {
    pub text: Option<String>,
    pub png: Option<Arc<Vec<u8>>>,
}

pub struct Clipboard {
    window: Window,
    atoms: Atoms,
    items: Vec<Item>,
    candidates: Vec<Candidate>,
    visible: Vec<usize>,
    search: SearchEngine,
    cache_dir: Option<PathBuf>,
    query: String,
    cursor: usize,
    view_start: usize,
    mode: InputMode,
    selected: usize,
    keyboard_selection: bool,
    offset: i32,
    scroll_target: i32,
    /// Origin of the in-flight eased horizontal scroll.
    scroll_from: i32,
    scroll_anchor: Instant,
    /// Current vertical scroll position inside the active card's text.
    card_scroll: f32,
    /// Target and animation origin for smooth vertical card scrolling.
    card_scroll_target: f32,
    card_scroll_from: f32,
    card_scroll_started: Instant,
    card_scroll_anchor: usize,
    /// Remember each entry's last text offset independently.
    card_scroll_offsets: HashMap<String, f32>,
    /// When hover leaves an entry, animate that entry's saved offset to zero
    /// without tying the animation to the newly selected card.
    card_scroll_animations: HashMap<String, CardScrollAnimation>,
    active: bool,
    dirty: bool,
    drag: Option<Drag>,
    scrollbar_drag: Option<ScrollbarDrag>,
    notice: Option<ClipboardNotice>,
    /// Captures run on their own X connection so a slow copying app cannot
    /// block the WM (and every app waiting on the clipboard).
    capture_rx: Option<Receiver<(u64, Option<CaptureResult>)>>,
    /// Wakes the WM's `poll(2)` as soon as the capture worker sends its result,
    /// so no periodic 16 ms polling is needed to notice a finished copy.
    capture_wake: Option<Arc<OwnedFd>>,
    capture_gen: u64,
    capture_started: Option<Instant>,
    outgoing: Vec<OutgoingTransfer>,
    owned: Option<Item>,
    next_id: u64,
    caret_base: Instant,
    caret_visible: bool,
    next_save: Option<Instant>,
    /// Background history write, so a large image history never stalls the
    /// event loop (and every paste waiting on it).
    save_thread: Option<std::thread::JoinHandle<()>>,
    drw: Option<Drw>,
    /// GL glyph renderer and Kawase bloom shared with Finder's text path, so
    /// card entries scale and blur with the same machinery as filter rows.
    /// Declared before the EGL surface so their textures are released while
    /// the context is still current.
    gl_font: Option<GlFont>,
    bloom: Option<Bloom>,
    gpu_surface: Option<EglSurface>,
    image_cache: HashMap<(String, i32, i32), std::sync::Arc<Vec<u32>>>,
    /// Reuse uploaded GL textures across animation frames and strip scrolling.
    gpu_texture_cache: HashMap<(u32, u32, u64), (GLuint, std::sync::Arc<Vec<u32>>)>,
    /// Offscreen glyph rasters for visible text cards, keyed by item, scroll
    /// offset and resting card size.
    text_texture_cache: HashMap<(String, i32, i32, i32), TextTexture>,
    /// Wrapped text is immutable per history item and only depends on the font
    /// and card width, so keep the measured lines rather than recomputing them
    /// for every horizontal animation frame.
    text_layout_cache: HashMap<String, std::sync::Arc<Vec<String>>>,
    gpu_panel_cache: HashMap<(u32, u32), std::sync::Arc<Vec<u32>>>,
    /// Memoized antialiased rounded-rect surfaces, reused across every frame so
    /// scrolling/hover only re-composites instead of regenerating pixels.
    surface_cache: HashMap<(u32, u32, i32, u32), std::sync::Arc<Vec<u32>>>,
    card_metrics: Option<Metrics>,
    hovered_card: Option<usize>,
    hover_animations: HashMap<usize, HoverAnimation>,
    /// Per-card lift for keyboard selection, so the card being left lowers
    /// while the next one rises.
    selection_lifts: HashMap<usize, HoverAnimation>,
    search_animations: Vec<SearchAnimation>,
    pointer_pos: Option<(i32, i32)>,
    /// Card strip geometry for the current `items` order. It does not depend
    /// on the scroll offset, so hover hit-testing, scrolling and drawing reuse
    /// one computation until `items`/`visible` change.
    layout_cache: OnceCell<(Vec<Card>, i32)>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn intern(conn: &RustConnection, name: &[u8]) -> Result<Atom> {
    Ok(conn.intern_atom(false, name)?.reply()?.atom)
}

fn state_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_STATE_HOME") {
        let path = PathBuf::from(dir);
        if path.is_absolute() {
            return Some(path.join("dwm"));
        }
    }
    std::env::var_os("HOME").map(|home| Path::new(&home).join(".local/state/dwm"))
}

fn clipboard_cache_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        let path = PathBuf::from(dir);
        if path.is_absolute() {
            return Some(path.join("rwm/clipboard"));
        }
    }
    std::env::var_os("HOME").map(|home| Path::new(&home).join(".cache/rwm/clipboard"))
}

fn restricted_dir(path: &Path) -> Result {
    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn write_private(path: &Path, contents: &[u8]) -> Result {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// A history write prepared on the event loop and handed to a worker thread.
struct SaveJob {
    dir: PathBuf,
    images: Vec<(PathBuf, Arc<Vec<u8>>)>,
    index: Vec<u8>,
}

fn run_save(job: SaveJob) -> Result {
    restricted_dir(&job.dir)?;
    for (path, bytes) in &job.images {
        atomic_write(path, bytes)?;
    }
    // The index is written last, so it never names an image that is missing.
    atomic_write(&job.dir.join("index.json"), &job.index)
}

fn atomic_write(path: &Path, contents: &[u8]) -> Result {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    write_private(&tmp, contents)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Premultiply an unpacked RGBA sample into the `0xAARRGGBB` form XRender uses.
fn pack_premultiplied(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let a16 = a as u32;
    let r = (r as u32 * a16 + 127) / 255;
    let g = (g as u32 * a16 + 127) / 255;
    let b = (b as u32 * a16 + 127) / 255;
    (a16 << 24) | (r << 16) | (g << 8) | b
}

/// Coverage of a rounded rectangle, using the standard signed-distance form.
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

fn rounded_rect_pixels(w: u32, h: u32, radius: i32, r: u8, g: u8, b: u8, a: u8) -> Vec<u32> {
    let mut pixels = vec![0u32; (w * h) as usize];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let coverage = rounded_coverage(x as f64, y as f64, w as f64, h as f64, radius as f64);
            if coverage <= 0.0 {
                continue;
            }
            let alpha = ((a as f64 * coverage) + 0.5) as u8;
            pixels[(y as usize * w as usize) + x as usize] = pack_premultiplied(r, g, b, alpha);
        }
    }
    pixels
}

fn rounded_border_pixels(w: u32, h: u32, radius: i32, thickness: i32, argb: u32) -> Vec<u32> {
    let mut pixels = vec![0u32; (w * h) as usize];
    let thickness = thickness.max(1);
    let a = (argb >> 24) as u8;
    let unpremultiply = |shift: u32| {
        if a == 0 {
            0
        } else {
            ((((argb >> shift) & 0xff) * 255 + a as u32 / 2) / a as u32).min(255) as u8
        }
    };
    let (r, g, b) = (unpremultiply(16), unpremultiply(8), unpremultiply(0));
    let inner_w = (w as i32 - 2 * thickness).max(0) as f64;
    let inner_h = (h as i32 - 2 * thickness).max(0) as f64;
    let inner_radius = (radius - thickness).max(0) as f64;
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let outer = rounded_coverage(x as f64, y as f64, w as f64, h as f64, radius as f64);
            let inner = if inner_w > 0.0 && inner_h > 0.0 {
                rounded_coverage(
                    (x - thickness) as f64,
                    (y - thickness) as f64,
                    inner_w,
                    inner_h,
                    inner_radius,
                )
            } else {
                0.0
            };
            let coverage = (outer - inner).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let alpha = ((a as f64 * coverage) + 0.5) as u8;
                pixels[y as usize * w as usize + x as usize] = pack_premultiplied(r, g, b, alpha);
            }
        }
    }
    pixels
}

fn image_pixels(png: &[u8], w: u32, h: u32, radius: i32) -> Option<Vec<u32>> {
    let decoded = image::load_from_memory(png).ok()?.to_rgba8();
    // Resize by height, keep aspect, then center-crop to target width (no stretch).
    let src_w = decoded.width().max(1);
    let src_h = decoded.height().max(1);
    let scale = h as f64 / src_h as f64;
    let scaled_w = ((src_w as f64 * scale).round() as u32).max(1);
    let scaled_h = h.max(1);
    let resized = image::imageops::resize(
        &decoded,
        scaled_w,
        scaled_h,
        image::imageops::FilterType::Lanczos3,
    );
    let crop_w = w.min(scaled_w);
    let crop_h = h.min(scaled_h);
    let crop_x = scaled_w.saturating_sub(crop_w) / 2;
    let crop_y = scaled_h.saturating_sub(crop_h) / 2;
    let cropped = image::imageops::crop_imm(&resized, crop_x, crop_y, crop_w, crop_h).to_image();

    let mut pixels = vec![0u32; (w * h) as usize];
    let offset_x = ((w - crop_w) / 2) as i32;
    let offset_y = ((h - crop_h) / 2) as i32;
    for (i, pixel) in cropped.as_raw().chunks_exact(4).enumerate() {
        let cx = (i % crop_w as usize) as i32;
        let cy = (i / crop_w as usize) as i32;
        let x = cx + offset_x;
        let y_pos = cy + offset_y;
        let coverage = rounded_coverage(x as f64, y_pos as f64, w as f64, h as f64, radius as f64);
        let alpha = ((pixel[3] as f64 * coverage) + 0.5) as u8;
        pixels[y_pos as usize * w as usize + x as usize] =
            pack_premultiplied(pixel[0], pixel[1], pixel[2], alpha);
    }
    Some(pixels)
}

fn soften_argb(pixels: &[u32], w: u32, h: u32, blur: f32, alpha: f32) -> Vec<u32> {
    let w = w as usize;
    let h = h as usize;
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let radius = (blur * 1.5).round().clamp(0.0, 4.0) as isize;
    let mut softened = pixels.to_vec();
    if radius > 0 {
        let mut horizontal = vec![0u32; pixels.len()];
        let channels = [24, 16, 8, 0];
        for y in 0..h {
            for x in 0..w {
                let start = (x as isize - radius).max(0) as usize;
                let end = (x as isize + radius).min(w as isize - 1) as usize;
                let count = (end - start + 1) as u32;
                let mut sums = [0u32; 4];
                for sx in start..=end {
                    let pixel = pixels[y * w + sx];
                    for (sum, shift) in sums.iter_mut().zip(channels) {
                        *sum += (pixel >> shift) & 0xff;
                    }
                }
                horizontal[y * w + x] = channels
                    .iter()
                    .zip(sums)
                    .fold(0u32, |pixel, (shift, sum)| pixel | ((sum / count) << shift));
            }
        }
        for y in 0..h {
            for x in 0..w {
                let start = (y as isize - radius).max(0) as usize;
                let end = (y as isize + radius).min(h as isize - 1) as usize;
                let count = (end - start + 1) as u32;
                let mut sums = [0u32; 4];
                for sy in start..=end {
                    let pixel = horizontal[sy * w + x];
                    for (sum, shift) in sums.iter_mut().zip(channels) {
                        *sum += (pixel >> shift) & 0xff;
                    }
                }
                softened[y * w + x] = channels
                    .iter()
                    .zip(sums)
                    .fold(0u32, |pixel, (shift, sum)| pixel | ((sum / count) << shift));
            }
        }
    }
    if alpha >= 0.999 {
        return softened;
    }
    let alpha = alpha.clamp(0.0, 1.0);
    softened
        .into_iter()
        .map(|pixel| {
            let mut scaled = 0;
            for shift in [24, 16, 8, 0] {
                let channel = ((pixel >> shift) & 0xff) as f32;
                scaled |= ((channel * alpha).round() as u32) << shift;
            }
            scaled
        })
        .collect()
}

fn normalize_image(bytes: Vec<u8>, target: Atom, atoms: Atoms) -> Option<(Vec<u8>, u32, u32)> {
    if bytes.is_empty() || bytes.len() > MAX_CAPTURE_IMAGE_BYTES {
        return None;
    }
    let decoded = image::load_from_memory(&bytes).ok()?;
    let (width, height) = (decoded.width(), decoded.height());
    if width == 0 || height == 0 {
        return None;
    }
    if target == atoms.image_png {
        return Some((bytes, width, height));
    }
    let rgba = decoded.to_rgba8();
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png);
    image::ImageEncoder::write_image(
        encoder,
        rgba.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .ok()?;
    Some((png, width, height))
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(hi) = (bytes[i + 1] as char).to_digit(16)
            && let Some(lo) = (bytes[i + 2] as char).to_digit(16)
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn uri_names(uri: &str) -> String {
    let mut names = Vec::new();
    for line in uri.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let decoded = percent_decode(line);
        let name = decoded
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim();
        if !name.is_empty() && !names.iter().any(|old| old == name) {
            names.push(name.to_string());
        }
    }
    names.join(" ")
}

fn image_label(item: &Item) -> String {
    match (item.image_w, item.image_h) {
        (Some(w), Some(h)) => format!("image {w}x{h}"),
        _ => "image".to_string(),
    }
}

fn text_label(item: &Item) -> String {
    item.text
        .as_deref()
        .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
        .unwrap_or("")
        .trim()
        .chars()
        .take(160)
        .collect()
}

impl Item {
    fn candidate(&self) -> Candidate {
        let image = image_label(self);
        let label = {
            let text = text_label(self);
            if text.is_empty() { image.clone() } else { text }
        };
        let mut search = String::new();
        if let Some(text) = &self.text {
            search.push_str(text);
            search.push(' ');
        }
        if let Some(uri) = &self.uri {
            search.push_str(&uri_names(uri));
            search.push(' ');
        }
        search.push_str(&image);
        Candidate {
            id: self.id.clone(),
            label,
            search_text: search,
        }
    }

    fn stored(&self) -> StoredItem {
        StoredItem {
            id: self.id.clone(),
            created: self.created,
            text: self.text.clone(),
            uri: self.uri.clone(),
            image_file: self.image_file.clone(),
            image_w: self.image_w,
            image_h: self.image_h,
        }
    }
}

fn fit_prefix<F>(text: &str, max_width: i32, width: &mut F) -> usize
where
    F: FnMut(&str) -> i32,
{
    if width(text) <= max_width {
        return text.len();
    }
    let mut end = 0usize;
    for (index, _) in text.char_indices() {
        let next = index
            + text[index..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(1);
        if width(&text[..next]) > max_width {
            break;
        }
        end = next;
    }
    end
}

fn truncate_line(text: &str, max_width: i32, metrics: &Metrics) -> String {
    let width = |s: &str| metrics.text_width(s);
    let mut end = fit_prefix(text, max_width, &mut |s| width(s));
    let full = end == text.len();
    if !full {
        // Leave room for an ellipsis, then append it if it fits.
        end = fit_prefix(&text[..end], (max_width - width("…")).max(0), &mut |s| {
            width(s)
        });
    }
    let mut line = text[..end].to_string();
    if !full {
        line.push('…');
    }
    line
}

fn wrap_text(text: &str, max_width: i32, max_lines: usize, metrics: &Metrics) -> Vec<String> {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in normalized.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if metrics.text_width(&candidate) <= max_width {
            current = candidate;
            continue;
        }
        if !current.is_empty() {
            lines.push(current);
            current = word.to_string();
        } else {
            let mut rest = word;
            while !rest.is_empty() && lines.len() + 1 < max_lines {
                let end = fit_prefix(rest, max_width, &mut |s| metrics.text_width(s));
                if end == 0 {
                    break;
                }
                lines.push(rest[..end].to_string());
                rest = &rest[end..];
            }
            current = rest.to_string();
        }
        if lines.len() >= max_lines.saturating_sub(1) {
            break;
        }
    }
    if !current.is_empty() && lines.len() < max_lines {
        lines.push(current);
    }
    if lines.len() == max_lines && lines.len() > 1 {
        let last = lines.pop().unwrap();
        let merged = format!("{} {}", lines.last().cloned().unwrap_or_default(), last);
        let stub = truncate_line(&merged, max_width, metrics);
        lines.pop();
        lines.push(stub);
    }
    lines
}

/// Wrap multi-paragraph clipboard text, preserving blank line breaks between
/// paragraphs, capped so no single entry can allocate unbounded lines.
fn wrap_multiline(text: &str, max_width: i32, metrics: &Metrics) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        for line in wrap_text(paragraph, max_width, CARD_MAX_LINES, metrics) {
            lines.push(line);
            if lines.len() >= CARD_MAX_LINES {
                return lines;
            }
        }
    }
    lines
}

/// Rasterize a text card's glyphs into a card-sized offscreen texture. Search
/// transitions reuse the texture, so a 180 ms animation only pays the glyph
/// draw cost once instead of once per frame.
fn card_text_texture(
    cache: &mut HashMap<(String, i32, i32, i32), TextTexture>,
    c: &CompatGl,
    font: &GlFont,
    target: GLuint,
    frame_w: u32,
    frame_h: u32,
    key: (String, i32, i32, i32),
    text: &GpuCardText,
    card_w: i32,
    card_h: i32,
) -> Option<GLuint> {
    if let Some(entry) = cache.get(&key) {
        return Some(entry.texture);
    }
    let w = card_w.max(1) as u32;
    let h = card_h.max(1) as u32;
    unsafe {
        let mut texture = 0;
        gl::GenTextures(1, &mut texture);
        if texture == 0 {
            return None;
        }
        gl::BindTexture(gl::TEXTURE_2D, texture);
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as GLint);
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as GLint);
        gl::TexParameteri(
            gl::TEXTURE_2D,
            gl::TEXTURE_WRAP_S,
            gl::CLAMP_TO_EDGE as GLint,
        );
        gl::TexParameteri(
            gl::TEXTURE_2D,
            gl::TEXTURE_WRAP_T,
            gl::CLAMP_TO_EDGE as GLint,
        );
        gl::TexImage2D(
            gl::TEXTURE_2D,
            0,
            gl::RGBA as GLint,
            w as GLsizei,
            h as GLsizei,
            0,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
            std::ptr::null(),
        );
        let mut framebuffer = 0;
        gl::GenFramebuffers(1, &mut framebuffer);
        if framebuffer == 0 {
            gl::DeleteTextures(1, &texture);
            return None;
        }
        gl::BindFramebuffer(gl::FRAMEBUFFER, framebuffer);
        gl::FramebufferTexture2D(
            gl::FRAMEBUFFER,
            gl::COLOR_ATTACHMENT0,
            gl::TEXTURE_2D,
            texture,
            0,
        );
        if gl::CheckFramebufferStatus(gl::FRAMEBUFFER) != gl::FRAMEBUFFER_COMPLETE {
            gl::BindFramebuffer(gl::FRAMEBUFFER, target);
            gl::DeleteFramebuffers(1, &framebuffer);
            gl::DeleteTextures(1, &texture);
            return None;
        }

        gl::Viewport(0, 0, w as GLsizei, h as GLsizei);
        gl::Disable(gl::SCISSOR_TEST);
        gl::Disable(gl::BLEND);
        gl::ClearColor(0.0, 0.0, 0.0, 0.0);
        gl::Clear(gl::COLOR_BUFFER_BIT);

        c.matrix_mode(0x1701); // GL_PROJECTION
        c.push_matrix();
        c.load_identity();
        c.ortho(0.0, w as f64, h as f64, 0.0, -1.0, 1.0);
        c.matrix_mode(0x1700); // GL_MODELVIEW
        c.push_matrix();
        c.load_identity();

        let text_w = text.text_w.max(1) as u32;
        for (line_index, line) in text.lines.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let rel_y = TEXT_PAD + line_index as i32 * text.line_h - text.scroll;
            if rel_y + text.font_h <= 0 {
                continue;
            }
            if rel_y >= card_h {
                break;
            }
            let baseline = rel_y + (text.font_h - font.height) / 2 + font.ascender();
            let _ = font.draw_text(line, TEXT_PAD, baseline, text_w, (1.0, 1.0, 1.0), 1.0);
        }

        c.matrix_mode(0x1700); // GL_MODELVIEW
        c.pop_matrix();
        c.matrix_mode(0x1701); // GL_PROJECTION
        c.pop_matrix();

        gl::BindFramebuffer(gl::FRAMEBUFFER, target);
        gl::Viewport(0, 0, frame_w as GLsizei, frame_h as GLsizei);

        if cache.len() >= TEXT_TEXTURE_CACHE_MAX {
            let stale: Vec<TextTexture> = cache.drain().map(|(_, value)| value).collect();
            for entry in stale {
                gl::DeleteFramebuffers(1, &entry.framebuffer);
                gl::DeleteTextures(1, &entry.texture);
            }
        }
        cache.insert(
            key,
            TextTexture {
                texture,
                framebuffer,
            },
        );
        Some(texture)
    }
}

impl Atoms {
    fn new(conn: &RustConnection) -> Result<Atoms> {
        let intern = |name: &[u8]| intern(conn, name);
        Ok(Atoms {
            clipboard: intern(b"CLIPBOARD")?,
            targets: intern(b"TARGETS")?,
            timestamp: intern(b"TIMESTAMP")?,
            multiple: intern(b"MULTIPLE")?,
            string: intern(b"STRING")?,
            utf8_string: intern(b"UTF8_STRING")?,
            text_plain_utf8: intern(b"text/plain;charset=utf-8")?,
            text_plain_utf8_upper: intern(b"text/plain;charset=UTF-8")?,
            text_uri_list: intern(b"text/uri-list")?,
            image_png: intern(b"image/png")?,
            image_jpeg: intern(b"image/jpeg")?,
            image_bmp: intern(b"image/bmp")?,
            image_gif: intern(b"image/gif")?,
            image_webp: intern(b"image/webp")?,
            incr: intern(b"INCR")?,
        })
    }
}

impl Clipboard {
    pub fn new(conn: &RustConnection, root: Window) -> Result<Clipboard> {
        let atoms = Atoms::new(conn)?;

        let attrs = conn.get_window_attributes(root)?.reply()?;
        let depth = conn
            .setup()
            .roots
            .iter()
            .find(|screen| screen.root == root)
            .map(|screen| screen.root_depth)
            .ok_or("root screen not found")?;
        let window = conn.generate_id()?;
        conn.create_window(
            depth,
            window,
            root,
            -16,
            -16,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            attrs.visual,
            &CreateWindowAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY)
                .override_redirect(1)
                .colormap(attrs.colormap),
        )?
        .check()?;

        let xfixes = conn
            .xfixes_query_version(5, 0)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some();
        if xfixes {
            if let Err(err) = conn.xfixes_select_selection_input(
                window,
                atoms.clipboard,
                x11rb::protocol::xfixes::SelectionEventMask::SET_SELECTION_OWNER
                    | x11rb::protocol::xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY,
            ) {
                eprintln!("rwm: clipboard: cannot watch CLIPBOARD: {err}");
            }
        } else {
            eprintln!("rwm: clipboard: XFixes unavailable; new copies will not be captured");
        }

        let search_dir = state_dir();
        let search = SearchEngine::with_paths(
            search_dir.as_ref().map(|dir| dir.join("clipboard-recent")),
            search_dir
                .as_ref()
                .map(|dir| dir.join("clipboard-frecency")),
        );
        let cache_dir = clipboard_cache_dir();
        let mut clipboard = Clipboard {
            window,
            atoms,
            items: Vec::new(),
            candidates: Vec::new(),
            visible: Vec::new(),
            search,
            cache_dir,
            query: String::new(),
            cursor: 0,
            view_start: 0,
            mode: InputMode::Search,
            selected: 0,
            keyboard_selection: false,
            offset: 0,
            scroll_target: 0,
            scroll_from: 0,
            scroll_anchor: Instant::now(),
            card_scroll: 0.0,
            card_scroll_target: 0.0,
            card_scroll_from: 0.0,
            card_scroll_started: Instant::now(),
            card_scroll_anchor: usize::MAX,
            card_scroll_offsets: HashMap::new(),
            card_scroll_animations: HashMap::new(),
            active: false,
            dirty: false,
            drag: None,
            scrollbar_drag: None,
            notice: None,
            capture_rx: None,
            capture_wake: capture_wake_fd(),
            capture_gen: 0,
            capture_started: None,
            outgoing: Vec::new(),
            owned: None,
            next_id: now_secs(),
            caret_base: Instant::now(),
            caret_visible: true,
            next_save: None,
            save_thread: None,
            drw: None,
            gpu_surface: None,
            gl_font: None,
            bloom: None,
            image_cache: HashMap::new(),
            gpu_texture_cache: HashMap::new(),
            text_texture_cache: HashMap::new(),
            text_layout_cache: HashMap::new(),
            gpu_panel_cache: HashMap::new(),
            surface_cache: HashMap::new(),
            card_metrics: None,
            hovered_card: None,
            hover_animations: HashMap::new(),
            selection_lifts: HashMap::new(),
            search_animations: Vec::new(),
            pointer_pos: None,
            layout_cache: OnceCell::new(),
        };
        clipboard.load();
        clipboard.rebuild_candidates();
        Ok(clipboard)
    }

    /// Lazily build the ARGB drawing context once the Xlib display and bar
    /// visual are known. Falls back to the default visual without ARGB.
    pub fn prepare(
        &mut self,
        dpy: *mut xlib::Display,
        screen: i32,
        root: u64,
        visual: *mut Visual,
        colormap: u64,
        depth: u32,
    ) -> Result {
        let drw = if visual.is_null() {
            Drw::new(dpy, screen, root)?
        } else {
            Drw::with_visual(dpy, screen, root, visual, colormap, depth)?
        };
        self.gpu_surface = if visual.is_null() {
            None
        } else {
            Some(EglSurface::new(
                dpy,
                visual,
                config::CLIPBOARD_WIDTH as u32,
                config::CLIPBOARD_HEIGHT as u32,
                config::EGL_FALLBACK != 0,
            )?)
        };
        // The EGL context is current here, so the shared Finder glyph renderer
        // and its Kawase bloom can be built before the first frame.
        self.gl_font = finder::Finder::gl_font_for_names(dpy, screen, &CLIPBOARD_FONTS).ok();
        self.bloom = if self.gpu_surface.is_some() {
            Bloom::new().ok()
        } else {
            None
        };
        self.drw = Some(drw);
        self.card_metrics = Metrics::new_with_fonts(dpy, screen, &CLIPBOARD_FONTS).ok();
        Ok(())
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Whether the pointer is over a card (or a drag is already running), so
    /// the WM can show the hand cursor for the draggable strip.
    pub fn draggable_at(&self, x: i32, y: i32) -> bool {
        self.drag.is_some() || self.card_at(x, y).is_some()
    }

    pub fn is_selection(&self, selection: Atom) -> bool {
        selection == self.atoms.clipboard
    }

    pub fn open(&mut self) {
        if self.active {
            return;
        }
        self.active = true;
        self.query.clear();
        self.cursor = 0;
        self.view_start = 0;
        self.mode = InputMode::Search;
        self.selected = 0;
        self.keyboard_selection = false;
        self.offset = 0;
        self.scroll_target = 0;
        self.scroll_from = 0;
        self.card_scroll = 0.0;
        self.card_scroll_target = 0.0;
        self.card_scroll_from = 0.0;
        self.card_scroll_started = Instant::now();
        self.card_scroll_anchor = usize::MAX;
        self.card_scroll_offsets.clear();
        self.card_scroll_animations.clear();
        self.drag = None;
        self.hovered_card = None;
        self.hover_animations.clear();
        self.selection_lifts.clear();
        self.search_animations.clear();
        self.pointer_pos = None;
        self.caret_base = Instant::now();
        self.caret_visible = true;
        self.rerank();
        self.dirty = true;
    }

    pub fn close(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        self.drag = None;
        self.dirty = true;
    }

    // -----------------------------------------------------------------------
    // X selection handling
    // -----------------------------------------------------------------------

    pub fn selection_owner_changed(
        &mut self,
        _conn: &RustConnection,
        event: &XfixesSelectionNotifyEvent,
    ) -> Result {
        if event.selection != self.atoms.clipboard {
            return Ok(());
        }
        if event.owner == NONE || event.owner == self.window {
            // Ownership moved to us or was cleared; any worker still reading
            // the previous owner now holds stale data.
            self.capture_gen = self.capture_gen.wrapping_add(1);
            self.capture_rx = None;
            self.capture_started = None;
            return Ok(());
        }
        // Read the new selection on a worker connection. The copying app may
        // not answer for a while (or may not run its event loop at all), and
        // doing this on the WM connection would freeze every client waiting
        // for a paste or for the bar to repaint.
        self.capture_gen = self.capture_gen.wrapping_add(1);
        let generation = self.capture_gen;
        let atoms = self.atoms;
        let time = event.selection_timestamp;
        let (tx, rx) = mpsc::channel();
        let wake = self.capture_wake.clone();
        let spawned = std::thread::Builder::new()
            .name("rwm-clipboard-capture".into())
            .spawn(move || {
                let result = capture_clipboard(atoms, time);
                // A cancelled capture has no receiver; skip the wake-up.
                if tx.send((generation, result)).is_ok() {
                    signal_capture_wake(wake.as_deref());
                }
            });
        if let Err(err) = spawned {
            eprintln!("rwm: clipboard: cannot start capture worker: {err}");
            self.capture_rx = None;
            self.capture_started = None;
            return Ok(());
        }
        self.capture_rx = Some(rx);
        self.capture_started = Some(Instant::now());
        Ok(())
    }

    /// Integrate a capture result sent by the worker. Returns true when the
    /// history changed and the bar needs a repaint.
    pub fn poll_capture(&mut self, now: Instant) -> bool {
        // A worker signals through the eventfd after sending. When a timed
        // refresh already ran before poll(2) noticed the wake, consume the
        // token here so the next wait does not do one redundant frame.
        if self.capture_rx.is_some() {
            let _ = self.drain_capture_wake();
        }
        let mut changed = false;
        match self.capture_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok((generation, result))) => {
                self.capture_rx = None;
                self.capture_started = None;
                if generation == self.capture_gen {
                    changed = self.finish_capture(result);
                }
            }
            Some(Err(TryRecvError::Empty)) => {}
            Some(Err(TryRecvError::Disconnected)) => {
                self.capture_rx = None;
                self.capture_started = None;
            }
            None => {}
        }
        if self
            .capture_started
            .is_some_and(|started| now.saturating_duration_since(started) >= CAPTURE_TIMEOUT)
        {
            // The worker is detached; drop its channel so a hung source app
            // cannot keep a stale capture alive.
            self.capture_rx = None;
            self.capture_started = None;
        }
        changed
    }

    pub fn selection_request(
        &mut self,
        conn: &RustConnection,
        event: &SelectionRequestEvent,
    ) -> Result {
        if event.selection != self.atoms.clipboard {
            return Ok(());
        }
        let property = if event.property == NONE {
            event.target
        } else {
            event.property
        };
        let item = self.owned.as_ref();
        let mut targets = vec![self.atoms.targets, self.atoms.timestamp];
        if item.is_some_and(|item| item.text.is_some()) {
            targets.extend([
                self.atoms.utf8_string,
                self.atoms.string,
                self.atoms.text_plain_utf8,
                self.atoms.text_plain_utf8_upper,
            ]);
        }
        if item.is_some_and(|item| item.uri.is_some()) {
            targets.push(self.atoms.text_uri_list);
        }
        if item.is_some_and(|item| item.image.is_some()) {
            targets.push(self.atoms.image_png);
        }

        let supplied = if event.target == self.atoms.targets {
            conn.change_property32(
                PropMode::REPLACE,
                event.requestor,
                property,
                AtomEnum::ATOM,
                &targets,
            )?;
            true
        } else if event.target == self.atoms.timestamp {
            conn.change_property32(
                PropMode::REPLACE,
                event.requestor,
                property,
                AtomEnum::INTEGER,
                &[event.time],
            )?;
            true
        } else if event.target == self.atoms.multiple {
            false
        } else if let Some(item) = item {
            let bytes: Option<&[u8]> = if event.target == self.atoms.image_png {
                item.image.as_ref().map(|image| image.as_slice())
            } else if event.target == self.atoms.text_uri_list {
                item.uri.as_deref().map(|text| text.as_bytes())
            } else if [
                self.atoms.utf8_string,
                self.atoms.string,
                self.atoms.text_plain_utf8,
                self.atoms.text_plain_utf8_upper,
            ]
            .contains(&event.target)
            {
                item.text.as_deref().map(|text| text.as_bytes())
            } else {
                None
            };
            match bytes {
                Some(bytes) if bytes.len() > INCR_THRESHOLD => {
                    // Advertise INCR with an empty property. The first chunk
                    // is sent when the requestor deletes it. Add (rather than
                    // replace) our PROPERTY_CHANGE selection so a managed
                    // requestor keeps its normal title/focus notifications.
                    let restore_mask = conn
                        .get_window_attributes(event.requestor)
                        .ok()
                        .and_then(|cookie| cookie.reply().ok())
                        .map(|attrs| attrs.your_event_mask)
                        .unwrap_or(EventMask::NO_EVENT);
                    conn.change_window_attributes(
                        event.requestor,
                        &ChangeWindowAttributesAux::new()
                            .event_mask(restore_mask | EventMask::PROPERTY_CHANGE),
                    )?;
                    conn.change_property8(
                        PropMode::REPLACE,
                        event.requestor,
                        property,
                        self.atoms.incr,
                        &[],
                    )?;
                    self.outgoing.push(OutgoingTransfer {
                        requestor: event.requestor,
                        property,
                        target: event.target,
                        data: bytes.to_vec(),
                        offset: 0,
                        started: Instant::now(),
                        restore_mask,
                    });
                    true
                }
                Some(bytes) => {
                    conn.change_property8(
                        PropMode::REPLACE,
                        event.requestor,
                        property,
                        event.target,
                        bytes,
                    )?;
                    true
                }
                None => false,
            }
        } else {
            false
        };

        let notify = SelectionNotifyEvent {
            response_type: xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: event.time,
            requestor: event.requestor,
            selection: event.selection,
            target: event.target,
            property: if supplied { property } else { NONE },
        };
        conn.send_event(false, event.requestor, EventMask::NO_EVENT, notify)?;
        // The requestor is blocked until this reply reaches the server. The
        // main loop waits with poll(2), which does not flush x11rb's write
        // buffer, so without this the paste waits for the next unrelated X
        // request that happens to flush.
        conn.flush()?;
        Ok(())
    }

    /// Whether a PropertyNotify belongs to a large selection hand-off. The
    /// requestor deletes the property after reading each chunk, which is the
    /// owner's signal to send the next one.
    pub fn wants_property_notify(&self, event: &PropertyNotifyEvent) -> bool {
        event.state == Property::DELETE
            && self.outgoing.iter().any(|transfer| {
                transfer.requestor == event.window && transfer.property == event.atom
            })
    }

    pub fn property_notify(
        &mut self,
        conn: &RustConnection,
        event: &PropertyNotifyEvent,
    ) -> Result {
        let Some(index) = self.outgoing.iter().position(|transfer| {
            transfer.requestor == event.window && transfer.property == event.atom
        }) else {
            return Ok(());
        };
        let mut finished = false;
        let requestor = self.outgoing[index].requestor;
        let restore_mask = self.outgoing[index].restore_mask;
        {
            let transfer = &mut self.outgoing[index];
            let end = transfer
                .offset
                .saturating_add(INCR_CHUNK)
                .min(transfer.data.len());
            let chunk = if transfer.offset >= transfer.data.len() {
                finished = true;
                &[][..]
            } else {
                &transfer.data[transfer.offset..end]
            };
            conn.change_property8(
                PropMode::REPLACE,
                transfer.requestor,
                transfer.property,
                transfer.target,
                chunk,
            )?;
            transfer.offset = end;
        }
        conn.flush()?;
        if finished {
            self.outgoing.remove(index);
            // Our per-client PROPERTY_CHANGE selection on the requestor window
            // has served its purpose. Other transfers to the same window keep
            // it alive so they can still see their own deletes.
            if !self
                .outgoing
                .iter()
                .any(|transfer| transfer.requestor == requestor)
            {
                let _ = conn.change_window_attributes(
                    requestor,
                    &ChangeWindowAttributesAux::new().event_mask(restore_mask),
                );
            }
        }
        Ok(())
    }

    pub fn take_notice(&mut self) -> Option<ClipboardNotice> {
        self.notice.take()
    }

    pub fn clear_ownership(&mut self, event: &SelectionClearEvent) {
        if event.selection == self.atoms.clipboard && event.owner == self.window {
            self.owned = None;
        }
    }

    /// Adds a completed capture to the history. Returns true when an entry was
    /// actually added.
    fn finish_capture(&mut self, result: Option<CaptureResult>) -> bool {
        let Some(capture) = result else {
            return false;
        };
        let text = capture.text.and_then(|bytes| {
            if bytes.is_empty() || bytes.len() > MAX_CAPTURE_TEXT_BYTES {
                return None;
            }
            let text = String::from_utf8_lossy(&bytes)
                .replace('\0', "")
                .trim_end_matches(['\r', '\n'])
                .to_string();
            (!text.trim().is_empty()).then_some(text)
        });
        let uri = capture.uri.and_then(|bytes| {
            if bytes.is_empty() || bytes.len() > MAX_CAPTURE_TEXT_BYTES {
                return None;
            }
            let uri = String::from_utf8_lossy(&bytes)
                .replace('\0', "")
                .trim()
                .to_string();
            (!uri.is_empty()).then_some(uri)
        });
        if text.is_none() && uri.is_none() && capture.image.is_none() {
            return false;
        }
        let image = capture.image.map(Arc::new);
        if self
            .items
            .first()
            .is_some_and(|first| first.text == text && first.uri == uri && first.image == image)
        {
            return false;
        }
        let id = self.new_id();
        let image_file = if image.is_some() {
            Some(format!("{id}.png"))
        } else {
            None
        };
        let item = Item {
            id,
            created: now_secs(),
            text,
            uri,
            image,
            image_file,
            image_w: capture.image_w,
            image_h: capture.image_h,
        };
        self.notice = Some(ClipboardNotice {
            text: item.text.clone().or_else(|| item.uri.clone()),
            png: item.image.clone(),
        });
        self.items.insert(0, item);
        self.trim_items();
        self.rebuild_candidates();
        self.schedule_save();
        self.dirty = true;
        true
    }

    fn new_id(&mut self) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        self.next_id = self.next_id.wrapping_add(1);
        format!("{nanos:016x}-{:04x}", self.next_id & 0xffff)
    }

    // -----------------------------------------------------------------------
    // Search and layout
    // -----------------------------------------------------------------------

    fn rebuild_candidates(&mut self) {
        self.candidates = self.items.iter().map(Item::candidate).collect();
        self.search.invalidate();
        self.search_animations.clear();
        self.rerank();
    }

    fn rerank(&mut self) {
        self.invalidate_layout();
        if self.query.trim().is_empty() {
            // Newest copy first, as required; history only breaks search ties.
            self.visible = (0..self.candidates.len()).collect();
        } else {
            self.visible = self.search.rank(&self.candidates, &self.query);
        }
        // After search/rearrange, start selection from the leftmost entry so
        // arrow keys move from the new order's first item.
        self.selected = 0;
        self.offset = 0;
        self.scroll_target = 0;
        self.scroll_from = 0;
        self.scroll_anchor = Instant::now();
        self.card_scroll = 0.0;
        self.card_scroll_target = 0.0;
        self.card_scroll_from = 0.0;
        self.card_scroll_started = Instant::now();
        self.card_scroll_anchor = usize::MAX;
        self.card_scroll_offsets.clear();
        self.card_scroll_animations.clear();
        self.hovered_card = None;
        self.hover_animations.clear();
        self.dirty = true;
        if let Some((x, y)) = self.pointer_pos {
            self.update_hover(x, y, Instant::now());
        }
    }

    fn search_snapshots(&self, now: Instant) -> HashMap<(usize, bool), (Card, SearchPose)> {
        let (cards, _) = self.layout();
        let mut snapshots = HashMap::new();
        let incoming: HashMap<(usize, bool), SearchPose> = self
            .search_animations
            .iter()
            .filter(|animation| !animation.outgoing)
            .map(|animation| {
                (
                    (animation.card.item, animation.card.image),
                    animation.pose(now),
                )
            })
            .collect();
        for &card in cards {
            let mut card = card;
            let pose = incoming
                .get(&(card.item, card.image))
                .copied()
                .unwrap_or(SearchPose {
                    x: (card.x - self.offset) as f32,
                    alpha: 1.0,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    blur: 0.0,
                });
            card.x = pose.x.round() as i32;
            snapshots.insert((card.item, card.image), (card, pose));
        }
        for animation in self
            .search_animations
            .iter()
            .filter(|animation| animation.outgoing)
        {
            let pose = animation.pose(now);
            if pose.alpha <= 0.001 {
                continue;
            }
            let mut card = animation.card;
            card.x = pose.x.round() as i32;
            snapshots.insert((card.item, card.image), (card, pose));
        }
        snapshots
    }

    fn start_search_animations(
        &mut self,
        previous: HashMap<(usize, bool), (Card, SearchPose)>,
        now: Instant,
    ) {
        self.search_animations.clear();
        let (cards, _) = self.layout();
        let mut next = HashMap::new();
        for card in cards {
            next.insert((card.item, card.image), *card);
        }
        for (&key, &card) in &next {
            let to = SearchPose {
                x: card.x as f32,
                alpha: 1.0,
                scale_x: 1.0,
                scale_y: 1.0,
                blur: 0.0,
            };
            let from = if let Some((_, pose)) = previous.get(&key).copied() {
                pose
            } else {
                let mut pose = to;
                pose.x += card.w as f32 * 0.35;
                pose.alpha = 0.0;
                pose.scale_x = 0.9;
                pose.scale_y = 0.7;
                pose.blur = SEARCH_TEXT_BLUR;
                pose
            };
            self.search_animations.push(SearchAnimation {
                card,
                from,
                to,
                started: now,
                outgoing: false,
            });
        }
        for (key, (card, from)) in previous {
            if next.contains_key(&key) {
                continue;
            }
            let mut to = from;
            to.alpha = 0.0;
            to.scale_x = 1.1;
            to.scale_y = 1.3;
            to.blur = SEARCH_TEXT_BLUR;
            self.search_animations.push(SearchAnimation {
                card,
                from,
                to,
                started: now,
                outgoing: true,
            });
        }
        self.dirty = true;
    }

    /// Card strip fills the panel between the header and bottom edge.
    fn card_h() -> i32 {
        (config::CLIPBOARD_HEIGHT - config::CLIPBOARD_SEARCH_H - CARD_EDGE).max(1)
    }

    fn rendered_card_h(card_h: i32, scale_y: f32) -> i32 {
        (card_h as f32 * scale_y).round().max(1.0) as i32
    }

    fn clip_width() -> i32 {
        config::CLIPBOARD_WIDTH - 2 * PANEL_EDGE
    }

    fn card_clip_width() -> i32 {
        config::CLIPBOARD_WIDTH - 2 * CARD_EDGE
    }

    fn image_card_size(&self, item: &Item) -> (i32, i32) {
        let (w, h) = match (item.image_w, item.image_h) {
            (Some(w), Some(h)) if h > 0 => (w.max(1), h),
            _ => return (config::CLIPBOARD_TEXT_CARD_W, Self::card_h()),
        };
        let card_h = Self::card_h();
        let max_w = ((config::CLIPBOARD_TEXT_CARD_W as f64) * 1.5).round() as i32;
        let max_w = max_w.min(Self::card_clip_width());
        let natural_w = ((w as f64 / h as f64) * card_h as f64).round() as i32;
        if natural_w <= max_w {
            (natural_w.max(config::CLIPBOARD_IMAGE_CARD_MIN_W), card_h)
        } else {
            // Too wide: clamp width, reduce height, keep aspect (no crop/stretch).
            let fit_h = ((max_w as f64 * h as f64) / w as f64).round() as i32;
            (max_w, fit_h.clamp(1, card_h))
        }
    }

    fn layout(&self) -> (&[Card], i32) {
        let (cards, content_w) = self.layout_cache.get_or_init(|| self.compute_layout());
        (cards.as_slice(), *content_w)
    }

    fn compute_layout(&self) -> (Vec<Card>, i32) {
        let mut cards = Vec::new();
        let mut x = CARD_EDGE;
        let card_h = Self::card_h();
        for &item_index in &self.visible {
            let item = &self.items[item_index];
            if item.image.is_some() {
                let (w, image_h) = self.image_card_size(item);
                cards.push(Card {
                    item: item_index,
                    image: true,
                    x,
                    w,
                    image_h,
                });
                x += w + CARD_GAP;
            }
            if item.text.is_some() {
                cards.push(Card {
                    item: item_index,
                    image: false,
                    x,
                    w: config::CLIPBOARD_TEXT_CARD_W,
                    image_h: card_h,
                });
                x += config::CLIPBOARD_TEXT_CARD_W + CARD_GAP;
            }
        }
        let content_w = if cards.is_empty() {
            0
        } else {
            (x - CARD_GAP) - CARD_EDGE
        };
        (cards, content_w)
    }

    /// Drop the cached card strip after `items`/`visible` changed.
    fn invalidate_layout(&mut self) {
        self.layout_cache.take();
    }

    fn max_offset(&self) -> i32 {
        let (_, content_w) = self.layout();
        (content_w - Self::card_clip_width()).max(0)
    }

    fn clamp_offset(&mut self) {
        self.offset = self.offset.clamp(0, self.max_offset());
        self.scroll_target = self.scroll_target.clamp(0, self.max_offset());
    }

    /// Each wheel step adds to the pending target, so total travel follows the
    /// finger's distance no matter how fast the events arrive.
    fn scroll_by(&mut self, delta: i32) {
        self.scroll_to(self.scroll_target + delta);
    }

    /// Animate the strip toward `target`; the eased settle runs in `tick()`.
    fn scroll_to(&mut self, target: i32) {
        let target = target.clamp(0, self.max_offset());
        if target == self.offset {
            self.scroll_target = target;
            return;
        }
        self.scroll_target = target;
        self.scroll_from = self.offset;
        self.scroll_anchor = Instant::now();
        self.dirty = true;
    }

    fn horizontal_scrollbar_geom(&self) -> (i32, i32, i32, i32) {
        let hsb_h = 3;
        let hsb_pad = 12;
        (
            hsb_pad,
            config::CLIPBOARD_HEIGHT - hsb_h - 4,
            config::CLIPBOARD_WIDTH - hsb_pad * 2,
            hsb_h,
        )
    }

    fn horizontal_scrollbar_hit(&self, x: i32, y: i32) -> bool {
        let (sb_x, sb_y, sb_w, sb_h) = self.horizontal_scrollbar_geom();
        let (_, content_w) = self.layout();
        content_w > Self::card_clip_width()
            && x >= sb_x - 4
            && x < sb_x + sb_w + 4
            && y >= sb_y - 6
            && y < config::CLIPBOARD_HEIGHT
    }

    fn vertical_scrollbar_hit(&self, x: i32, y: i32) -> Option<(usize, f32, f32)> {
        let card_index = self.card_index_at(x, y)?;
        self.vertical_scrollbar_hit_raw(card_index).filter(|_| {
            let (cards, _) = self.layout();
            let Some(card) = cards.get(card_index) else {
                return false;
            };
            let draw_x = card.x - self.offset;
            let sb_w = 3;
            let inset = 8;
            let sb_x = draw_x + card.w - inset - sb_w;
            let sb_y = config::CLIPBOARD_SEARCH_H + inset;
            let sb_h = (Self::card_h() - inset * 2).max(1);
            x >= sb_x - 4 && x < sb_x + sb_w + 4 && y >= sb_y && y < sb_y + sb_h
        })
    }

    fn vertical_scrollbar_hit_raw(&self, card_index: usize) -> Option<(usize, f32, f32)> {
        let card = self.layout().0.get(card_index).copied()?;
        let item_id = self.items.get(card.item)?.id.clone();
        let lines = self.text_layout_cache.get(&item_id)?;
        let line_h = self.card_metrics.as_ref()?.font_h.max(1) + TEXT_LINE_GAP;
        let card_h = Self::card_h();
        let area_h = (card_h - 2 * TEXT_PAD).max(1) as f32;
        let content_h = (lines.len() as i32 * line_h) as f32;
        let max_scroll = (content_h - area_h).max(0.0);
        if max_scroll <= 0.5 {
            return None;
        }
        let inset = 8;
        let sb_h = (card_h - inset * 2).max(1) as f32;
        Some((card_index, max_scroll, sb_h))
    }

    fn card_index_at(&self, local_x: i32, local_y: i32) -> Option<usize> {
        let y = config::CLIPBOARD_SEARCH_H;
        // Only the visible card viewport is interactive. Without the horizontal
        // bound, the clipped half card at the right edge could be hovered while
        // the pointer is already outside the popup.
        let left = CARD_EDGE;
        let right = CARD_EDGE + Self::card_clip_width();
        if local_y < y || local_y >= y + Self::card_h() || local_x < left || local_x >= right {
            return None;
        }
        let (cards, _) = self.layout();
        cards
            .iter()
            .enumerate()
            .find(|(_, card)| {
                let x = card.x - self.offset;
                local_x >= x && local_x < x + card.w
            })
            .map(|(index, _)| index)
    }

    fn card_at(&self, local_x: i32, local_y: i32) -> Option<usize> {
        let (cards, _) = self.layout();
        self.card_index_at(local_x, local_y)
            .and_then(|index| cards.get(index).map(|card| card.item))
    }

    fn advance_hover(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for animation in self.hover_animations.values_mut() {
            changed |= animation.advance(now);
        }
        self.hover_animations.retain(|index, animation| {
            Some(*index) == self.hovered_card || (animation.lift - animation.target).abs() >= 0.001
        });
        changed
    }

    fn selection_lift_animating(&self) -> bool {
        self.selection_lifts
            .values()
            .any(|animation| (animation.lift - animation.target).abs() >= 0.001)
    }

    fn advance_selection_lifts(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for animation in self.selection_lifts.values_mut() {
            changed |= animation.advance(now);
        }
        self.selection_lifts.retain(|_, animation| {
            animation.target != 0.0 || (animation.lift - animation.target).abs() >= 0.001
        });
        changed
    }

    /// Drop the pointer-hover lift so keyboard selection owns the animation.
    fn clear_hover_lift(&mut self, now: Instant) {
        self.hovered_card = None;
        for animation in self.hover_animations.values_mut() {
            animation.from = animation.lift;
            animation.target = 0.0;
            animation.anchor = now;
        }
        self.dirty = true;
    }

    fn cancel_selection_lift(&mut self, now: Instant) {
        let mut changed = false;
        for animation in self.selection_lifts.values_mut() {
            if animation.target != 0.0 || animation.lift != 0.0 {
                animation.from = animation.lift;
                animation.target = 0.0;
                animation.anchor = now;
                changed = true;
            }
        }
        if changed {
            self.dirty = true;
        }
    }

    /// Raise the cards of the keyboard-selected entry and lower the previous
    /// ones, keeping both transitions animated.
    fn raise_keyboard_selection(&mut self, now: Instant) {
        let Some(selected_item) = self.visible.get(self.selected).copied() else {
            return;
        };
        let (cards, _) = self.layout();
        let selected_indices: Vec<usize> = cards
            .iter()
            .enumerate()
            .filter_map(|(index, card)| (card.item == selected_item).then_some(index))
            .collect();

        // If the pointer already lifts one of these cards, transfer that lift
        // so it does not drop before rising again.
        for &index in &selected_indices {
            // Take over any in-flight hover lift so the card keeps rising from
            // wherever it currently is instead of dropping first.
            let hover_lift = self
                .hover_animations
                .remove(&index)
                .map_or(0.0, |animation| animation.lift);
            let animation = self
                .selection_lifts
                .entry(index)
                .or_insert_with(HoverAnimation::idle);
            animation.from = animation.lift.max(hover_lift);
            animation.target = HOVER_LIFT;
            animation.anchor = now;
        }
        for (index, animation) in self.selection_lifts.iter_mut() {
            if !selected_indices.contains(index) {
                animation.from = animation.lift;
                animation.target = 0.0;
                animation.anchor = now;
            }
        }
        self.clear_hover_lift(now);
        self.dirty = true;
    }

    fn update_hover(&mut self, x: i32, y: i32, now: Instant) {
        self.pointer_pos = Some((x, y));
        let hovered = self.card_index_at(x, y);
        if hovered == self.hovered_card {
            return;
        }
        self.advance_hover(now);
        let previous = self.hovered_card;
        self.hovered_card = hovered;
        for index in [previous, hovered].into_iter().flatten() {
            let animation = self
                .hover_animations
                .entry(index)
                .or_insert(HoverAnimation {
                    lift: 0.0,
                    from: 0.0,
                    target: 0.0,
                    anchor: now,
                });
            animation.from = animation.lift;
            animation.target = if Some(index) == hovered {
                HOVER_LIFT
            } else {
                0.0
            };
            animation.anchor = now;
        }
        self.dirty = true;
    }

    fn ensure_selection_visible(&mut self) {
        let (cards, _) = self.layout();
        let Some(selected_item) = self.visible.get(self.selected).copied() else {
            return;
        };
        let Some(card) = cards.iter().find(|card| card.item == selected_item) else {
            return;
        };
        let left = CARD_EDGE;
        let right = CARD_EDGE + Self::card_clip_width();
        let target = if card.x + card.w > self.offset + right {
            card.x + card.w - right
        } else if card.x < self.offset + left {
            card.x - left
        } else {
            self.scroll_target
        };
        self.scroll_to(target);
    }

    fn move_selection(&mut self, delta: i32) {
        self.keyboard_selection = true;
        let now = Instant::now();
        let next = if delta < 0 {
            self.selected.saturating_sub(1)
        } else {
            (self.selected + 1).min(self.visible.len().saturating_sub(1))
        };
        if next != self.selected {
            self.save_selected_card_scroll();
            self.selected = next;
            self.reset_card_scroll(next);
        }
        self.ensure_selection_visible();
        self.raise_keyboard_selection(now);
    }

    /// Nudge the selected card's internal scroll. `draw_cards` clamps it to the
    /// text's actual height (where the font metrics are available), so entries
    /// without overflow simply stay put.
    fn adjust_card_scroll(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        if let Some(item_id) = self
            .visible
            .get(self.selected)
            .and_then(|item| self.items.get(*item))
            .map(|item| item.id.clone())
        {
            self.card_scroll_animations.remove(&item_id);
        }
        self.card_scroll_anchor = self.selected;
        self.card_scroll_from = self.card_scroll;
        self.card_scroll_target = (self.card_scroll_target + delta as f32).max(0.0);
        self.card_scroll_started = Instant::now();
        self.dirty = true;
    }

    fn save_selected_card_scroll(&mut self) {
        if let Some(item_id) = self
            .visible
            .get(self.selected)
            .and_then(|item| self.items.get(*item))
            .map(|item| item.id.clone())
        {
            let scroll = if self.card_scroll_anchor == self.selected {
                self.card_scroll
            } else {
                0.0
            };
            self.card_scroll_offsets.insert(item_id, scroll);
        }
    }

    fn reset_card_scroll(&mut self, anchor: usize) {
        self.card_scroll = 0.0;
        self.card_scroll_target = 0.0;
        self.card_scroll_from = 0.0;
        self.card_scroll_started = Instant::now();
        self.card_scroll_anchor = anchor;
        if let Some(item_id) = self
            .visible
            .get(anchor)
            .and_then(|item| self.items.get(*item))
            .map(|item| item.id.clone())
        {
            self.card_scroll_animations.remove(&item_id);
            self.card_scroll_offsets.insert(item_id, 0.0);
        }
    }

    fn animate_card_scroll_to_top(&mut self, anchor: usize) {
        let Some(item_id) = self
            .visible
            .get(anchor)
            .and_then(|item| self.items.get(*item))
            .map(|item| item.id.clone())
        else {
            return;
        };
        let from = if self.card_scroll_anchor == anchor {
            self.card_scroll
        } else {
            self.card_scroll_offsets
                .get(&item_id)
                .copied()
                .unwrap_or(0.0)
        };
        if from <= 0.01 {
            self.card_scroll_offsets.insert(item_id.clone(), 0.0);
            self.card_scroll_animations.remove(&item_id);
        } else {
            self.card_scroll_animations.insert(
                item_id,
                CardScrollAnimation {
                    from,
                    started: Instant::now(),
                },
            );
        }
        self.dirty = true;
    }

    fn card_scroll_animating(&self) -> bool {
        (self.card_scroll - self.card_scroll_target).abs() >= 0.01
    }

    /// Memoized antialiased rounded-rect ARGB surface. Reusing the same buffer
    /// across frames (and across every card of a shared width) removes the
    /// per-frame pixel regeneration that made scrolling and hover lag.
    fn rounded_surface(
        cache: &mut HashMap<(u32, u32, i32, u32), std::sync::Arc<Vec<u32>>>,
        w: u32,
        h: u32,
        radius: i32,
        argb: u32,
    ) -> std::sync::Arc<Vec<u32>> {
        let key = (w, h, radius, argb);
        if let Some(surface) = cache.get(&key) {
            return std::sync::Arc::clone(surface);
        }
        if cache.len() >= SURFACE_CACHE_MAX {
            cache.clear();
        }
        let surface = std::sync::Arc::new(rounded_rect_pixels(
            w,
            h,
            radius,
            (argb >> 16) as u8,
            (argb >> 8) as u8,
            argb as u8,
            (argb >> 24) as u8,
        ));
        cache.insert(key, std::sync::Arc::clone(&surface));
        surface
    }

    fn rounded_border_surface(
        cache: &mut HashMap<(u32, u32, i32, u32), std::sync::Arc<Vec<u32>>>,
        w: u32,
        h: u32,
        radius: i32,
        argb: u32,
    ) -> std::sync::Arc<Vec<u32>> {
        // Negative radii distinguish outline surfaces from filled rounded rects.
        let key = (w, h, -radius.abs(), argb);
        if let Some(surface) = cache.get(&key) {
            return std::sync::Arc::clone(surface);
        }
        if cache.len() >= SURFACE_CACHE_MAX {
            cache.clear();
        }
        let surface =
            std::sync::Arc::new(rounded_border_pixels(w, h, radius, CARD_BORDER_PX, argb));
        cache.insert(key, std::sync::Arc::clone(&surface));
        surface
    }

    fn cursor_prev(s: &str, mut position: usize) -> usize {
        if position == 0 {
            return 0;
        }
        position -= 1;
        while position > 0 && s.as_bytes()[position] & 0xc0 == 0x80 {
            position -= 1;
        }
        position
    }

    fn cursor_next(s: &str, mut position: usize) -> usize {
        position = (position + 1).min(s.len());
        while position < s.len() && s.as_bytes()[position] & 0xc0 == 0x80 {
            position += 1;
        }
        position
    }

    fn query_changed(&mut self) {
        let now = Instant::now();
        let previous = self.active.then(|| self.search_snapshots(now));
        self.caret_base = Instant::now();
        self.caret_visible = true;
        self.mode = InputMode::Search;
        self.view_start = 0;
        self.rerank();
        if let Some(previous) = previous {
            self.start_search_animations(previous, now);
        }
    }

    fn take_selected(&mut self, conn: &RustConnection) -> Result {
        let Some(&item_index) = self.visible.get(self.selected) else {
            return Ok(());
        };
        let Some(item) = self.items.get(item_index) else {
            return Ok(());
        };
        self.search.record(&item.id);
        // Move last-clicked/selected entry to front, like Finder recent ordering.
        if item_index > 0 && item_index < self.items.len() {
            let picked = self.items.remove(item_index);
            self.items.insert(0, picked);
            self.rebuild_candidates();
        }
        self.owned = Some(self.items[0].clone());
        conn.set_selection_owner(self.window, self.atoms.clipboard, CURRENT_TIME)?
            .check()?;
        self.close();
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Input
    // -----------------------------------------------------------------------

    pub fn keypress(&mut self, conn: &RustConnection, sym: u32, state: u16) -> Result {
        use x11::keysym::*;
        match sym {
            XK_Escape => {
                self.close();
                return Ok(());
            }
            XK_Return | XK_KP_Enter => {
                self.take_selected(conn)?;
                return Ok(());
            }
            XK_Tab => {
                self.mode = match self.mode {
                    InputMode::Search => InputMode::Navigate,
                    InputMode::Navigate => InputMode::Search,
                };
                self.dirty = true;
                return Ok(());
            }
            XK_Up | XK_KP_Up => {
                self.move_selection(-1);
                return Ok(());
            }
            XK_Down | XK_KP_Down => {
                self.move_selection(1);
                return Ok(());
            }
            // The strip runs horizontally, so left/right move the selection.
            // Keep the search caret reachable with Ctrl+left/right.
            XK_Left | XK_KP_Left if state & CONTROL_MASK == 0 => {
                self.move_selection(-1);
                return Ok(());
            }
            XK_Right | XK_KP_Right if state & CONTROL_MASK == 0 => {
                self.move_selection(1);
                return Ok(());
            }
            XK_Left | XK_KP_Left => {
                let next = Self::cursor_prev(&self.query, self.cursor);
                if next != self.cursor {
                    self.cursor = next;
                    self.caret_base = Instant::now();
                    self.dirty = true;
                }
                return Ok(());
            }
            XK_Right | XK_KP_Right => {
                let next = Self::cursor_next(&self.query, self.cursor);
                if next != self.cursor {
                    self.cursor = next;
                    self.caret_base = Instant::now();
                    self.dirty = true;
                }
                return Ok(());
            }
            XK_Home | XK_KP_Home => {
                self.cursor = 0;
                self.caret_base = Instant::now();
                self.dirty = true;
                return Ok(());
            }
            XK_End | XK_KP_End => {
                self.cursor = self.query.len();
                self.caret_base = Instant::now();
                self.dirty = true;
                return Ok(());
            }
            XK_BackSpace => {
                if self.cursor > 0 {
                    let prev = Self::cursor_prev(&self.query, self.cursor);
                    self.query.replace_range(prev..self.cursor, "");
                    self.cursor = prev;
                    self.query_changed();
                }
                return Ok(());
            }
            XK_Delete => {
                if self.cursor < self.query.len() {
                    let next = Self::cursor_next(&self.query, self.cursor);
                    self.query.replace_range(self.cursor..next, "");
                    self.query_changed();
                }
                return Ok(());
            }
            _ => {}
        }
        if let Some(ch) = finder::Finder::key_char(sym, state)
            && self.query.len() + ch.len_utf8() < finder::MAX_QUERY
        {
            self.query.insert(self.cursor, ch);
            self.cursor += ch.len_utf8();
            self.query_changed();
        }
        Ok(())
    }

    pub fn button_press(&mut self, button: u8, state: u16, x: i32, y: i32) {
        self.keyboard_selection = false;
        self.cancel_selection_lift(Instant::now());
        match button {
            // Vertical wheel: over a card with rich text, scroll inside that
            // entry (clamped by the draw pass); Shift routes it to the strip.
            4 | 5 => {
                let direction = if button == 4 { -1 } else { 1 };
                if state & SHIFT_MASK != 0 {
                    self.scroll_by(direction * config::CLIPBOARD_WHEEL_STEP);
                    return;
                }
                if let Some(item) = self.card_at(x, y) {
                    if let Some(pos) = self.visible.iter().position(|i| *i == item) {
                        if pos != self.selected {
                            self.reset_card_scroll(pos);
                        }
                        self.selected = pos;
                    }
                    self.adjust_card_scroll(direction * config::CLIPBOARD_WHEEL_STEP / 2);
                    return;
                }
                self.scroll_by(direction * config::CLIPBOARD_WHEEL_STEP);
            }
            // The horizontal wheel and touchpad scroll the strip directly.
            6 | 7 => {
                let direction = if button == 6 { -1 } else { 1 };
                self.scroll_by(direction * config::CLIPBOARD_WHEEL_STEP);
            }
            1 => {
                if self.horizontal_scrollbar_hit(x, y) {
                    let (sb_x, _, sb_w, _) = self.horizontal_scrollbar_geom();
                    let (_, content_w) = self.layout();
                    let visible = Self::card_clip_width().max(1) as f32;
                    let max_off = (content_w as f32 - visible).max(1.0);
                    let thumb_w = ((visible / content_w.max(1) as f32) * sb_w as f32)
                        .max(18.0)
                        .min(sb_w as f32);
                    let track = (sb_w as f32 - thumb_w).max(1.0);
                    let thumb_x = sb_x as f32 + (self.offset as f32 / max_off) * track;
                    let grab_x = (x as f32 - thumb_x).clamp(0.0, thumb_w) as i32;
                    self.scrollbar_drag = Some(ScrollbarDrag::Horizontal {
                        grab_x,
                        start_offset: self.offset,
                    });
                    self.dirty = true;
                } else if let Some((card_index, max_scroll, sb_h)) =
                    self.vertical_scrollbar_hit(x, y)
                {
                    let scroll = if self.card_scroll_anchor == card_index {
                        self.card_scroll
                    } else {
                        self.visible
                            .get(card_index)
                            .and_then(|i| self.items.get(*i))
                            .and_then(|item| self.card_scroll_offsets.get(&item.id))
                            .copied()
                            .unwrap_or(0.0)
                    };
                    let thumb_h = ((sb_h / (max_scroll + sb_h)) * sb_h).max(18.0).min(sb_h);
                    let track = (sb_h - thumb_h).max(1.0);
                    let thumb_y = (scroll / max_scroll.max(1.0)) * track;
                    let local_y = (y - (config::CLIPBOARD_SEARCH_H + 8)) as f32;
                    let grab_y = (local_y - thumb_y).clamp(0.0, thumb_h) as i32;
                    self.scrollbar_drag = Some(ScrollbarDrag::Vertical {
                        grab_y,
                        start_scroll: scroll,
                        item: card_index,
                    });
                    self.selected = card_index;
                    self.card_scroll_anchor = card_index;
                    self.card_scroll = scroll;
                    self.card_scroll_target = scroll;
                    self.card_scroll_from = scroll;
                    self.dirty = true;
                } else if self.card_at(x, y).is_some() {
                    self.drag = Some(Drag {
                        x,
                        y,
                        offset: self.offset,
                        moved: false,
                    });
                } else if y < config::CLIPBOARD_SEARCH_H {
                    self.mode = InputMode::Search;
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }

    pub fn motion(&mut self, x: i32, y: i32, state: u16) {
        // A release that lands outside the popup can be missed by the grab.
        // Drop the drag then instead of following the pointer forever.
        if (self.drag.is_some() || self.scrollbar_drag.is_some()) && state & BUTTON1_MASK == 0 {
            self.drag = None;
            self.scrollbar_drag = None;
        }
        let now = Instant::now();
        self.keyboard_selection = false;
        self.cancel_selection_lift(now);
        self.update_hover(x, y, now);
        if let Some(drag) = self.drag.as_mut() {
            if (x - drag.x).abs() > 4 || (y - drag.y).abs() > 4 {
                drag.moved = true;
            }
            if drag.moved {
                self.offset = drag.offset - (x - drag.x);
                self.scroll_target = self.offset;
                self.clamp_offset();
                self.dirty = true;
                self.update_hover(x, y, now);
            }
            return;
        }
        if let Some(sb) = self.scrollbar_drag {
            match sb {
                ScrollbarDrag::Horizontal {
                    grab_x,
                    start_offset,
                } => {
                    let (sb_x, _, sb_w, _) = self.horizontal_scrollbar_geom();
                    let (_, content_w) = self.layout();
                    let visible = Self::card_clip_width().max(1) as f32;
                    let max_off = (content_w as f32 - visible).max(1.0);
                    let thumb_w = ((visible / content_w.max(1) as f32) * sb_w as f32)
                        .max(18.0)
                        .min(sb_w as f32);
                    let track = (sb_w as f32 - thumb_w).max(1.0);
                    let thumb_x =
                        (x as f32 - grab_x as f32).clamp(sb_x as f32, sb_x as f32 + track);
                    let new_off = ((thumb_x - sb_x as f32) / track) * max_off;
                    self.offset = new_off.round() as i32;
                    self.scroll_target = self.offset;
                    self.clamp_offset();
                    self.dirty = true;
                }
                ScrollbarDrag::Vertical {
                    grab_y,
                    start_scroll,
                    item,
                } => {
                    if let Some((_, max_scroll, sb_h)) = self.vertical_scrollbar_hit_raw(item) {
                        let thumb_h = ((sb_h / (max_scroll + sb_h)) * sb_h).max(18.0).min(sb_h);
                        let track = (sb_h - thumb_h).max(1.0);
                        let local_y = (y - (config::CLIPBOARD_SEARCH_H + 8)) as f32;
                        let thumb_y = (local_y - grab_y as f32).clamp(0.0, track);
                        let new_scroll = (thumb_y / track.max(1.0)) * max_scroll;
                        self.card_scroll_anchor = item;
                        self.selected = item;
                        self.card_scroll = new_scroll.clamp(0.0, max_scroll);
                        self.card_scroll_target = self.card_scroll;
                        self.card_scroll_from = self.card_scroll;
                        self.card_scroll_started = now;
                        self.dirty = true;
                    }
                }
            }
            return;
        }
        if let Some(card) = self.card_at(x, y)
            && let Some(position) = self.visible.iter().position(|item| *item == card)
        {
            if position != self.selected {
                let previous = self.selected;
                self.save_selected_card_scroll();
                self.animate_card_scroll_to_top(previous);
                self.selected = position;
                let item_id = self.items.get(card).map(|item| item.id.clone());
                self.card_scroll = item_id
                    .as_ref()
                    .and_then(|id| self.card_scroll_offsets.get(id))
                    .copied()
                    .unwrap_or(0.0);
                if let Some(item_id) = item_id {
                    // Stop an earlier leave-animation if the pointer comes
                    // back to this entry before it reaches the top.
                    self.card_scroll_animations.remove(&item_id);
                }
                self.card_scroll_target = self.card_scroll;
                self.card_scroll_from = self.card_scroll;
                self.card_scroll_started = now;
                self.card_scroll_anchor = position;
            }
            self.dirty = true;
        }
    }

    pub fn button_release(&mut self, conn: &RustConnection, button: u8, x: i32, y: i32) -> Result {
        if button != 1 {
            return Ok(());
        }
        if self.scrollbar_drag.take().is_some() {
            self.dirty = true;
            return Ok(());
        }
        let Some(drag) = self.drag.take() else {
            return Ok(());
        };
        if !drag.moved && self.card_at(drag.x, drag.y).is_some() {
            if let Some(card) = self.card_at(x, y)
                && let Some(position) = self.visible.iter().position(|item| *item == card)
            {
                self.selected = position;
            }
            self.take_selected(conn)?;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Persistence
    // -----------------------------------------------------------------------

    fn load(&mut self) {
        let Some(dir) = &self.cache_dir else {
            return;
        };
        let path = dir.join("index.json");
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => {
                eprintln!("rwm: clipboard: cannot read history: {err}");
                return;
            }
        };
        let index: StoredIndex = match serde_json::from_str(&contents) {
            Ok(index) => index,
            Err(err) => {
                eprintln!("rwm: clipboard: bad history index: {err}");
                return;
            }
        };
        let mut items = Vec::new();
        for stored in index.items {
            let image = stored.image_file.as_ref().and_then(|name| {
                let path = dir.join(name);
                fs::read(path)
                    .ok()
                    .filter(|bytes| !bytes.is_empty())
                    .map(Arc::new)
            });
            let image_file = if image.is_some() {
                stored.image_file.clone()
            } else {
                None
            };
            items.push(Item {
                id: stored.id,
                created: stored.created,
                text: stored.text,
                uri: stored.uri,
                image,
                image_file,
                image_w: stored.image_w,
                image_h: stored.image_h,
            });
        }
        items.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id)));
        self.items = items;
        self.trim_items();
    }

    fn trim_items(&mut self) {
        self.invalidate_layout();
        while self.items.len() > config::CLIPBOARD_MAX_ITEMS {
            self.items.pop();
        }
        let mut total = self
            .items
            .iter()
            .filter_map(|item| item.image.as_ref().map(|bytes| bytes.len() as u64))
            .sum::<u64>();
        while total > config::CLIPBOARD_MAX_IMAGE_BYTES && self.items.len() > 1 {
            let removed = self
                .items
                .pop()
                .and_then(|item| item.image.map(|image| image.len() as u64));
            total = total.saturating_sub(removed.unwrap_or(0));
        }
        self.image_cache.clear();
        self.text_layout_cache.clear();
    }

    fn schedule_save(&mut self) {
        if self.next_save.is_none() {
            self.next_save =
                Some(Instant::now() + Duration::from_millis(config::CLIPBOARD_SAVE_DELAY_MS));
        }
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        let mut changed = self.poll_capture(now);
        // A requestor that never deletes the property stops its INCR stream;
        // release the buffered payload instead of holding it forever.
        self.outgoing
            .retain(|transfer| now.saturating_duration_since(transfer.started) < OUTGOING_TIMEOUT);
        if self.active {
            changed |= self.advance_hover(now);
            changed |= self.advance_selection_lifts(now);
            if !self.search_animations.is_empty() {
                self.search_animations.retain(|animation| {
                    now.saturating_duration_since(animation.started) < SEARCH_ANIM
                });
                changed = true;
            }
            let step = ((now - self.caret_base).as_millis() / CARET_BLINK.as_millis()) % 2 == 0;
            if step != self.caret_visible {
                self.caret_visible = step;
                changed = true;
            }
            if self.offset != self.scroll_target {
                let elapsed = now
                    .saturating_duration_since(self.scroll_anchor)
                    .as_millis() as f32;
                let duration = config::CLIPBOARD_SCROLL_MS as f32;
                let progress = (elapsed / duration).clamp(0.0, 1.0);
                // Ease-out cubic: fast at first, decelerating into the target.
                let eased = 1.0 - (1.0 - progress).powi(3);
                let distance = self.scroll_target - self.scroll_from;
                self.offset = self.scroll_from + (distance as f32 * eased).round() as i32;
                if progress >= 1.0 {
                    self.offset = self.scroll_target;
                }
                changed = true;
                // While keyboard selection owns the strip, scrolling must not
                // re-hover the card under the idle pointer.
                if !self.keyboard_selection
                    && let Some((x, y)) = self.pointer_pos
                {
                    self.update_hover(x, y, now);
                }
            }
            if self.card_scroll_animating() {
                let elapsed = now
                    .saturating_duration_since(self.card_scroll_started)
                    .as_millis() as f32;
                let duration = config::CLIPBOARD_SCROLL_MS as f32;
                let progress = (elapsed / duration).clamp(0.0, 1.0);
                // Ease-out cubic, matching the strip's horizontal scroll.
                let eased = 1.0 - (1.0 - progress).powi(3);
                self.card_scroll = self.card_scroll_from
                    + (self.card_scroll_target - self.card_scroll_from) * eased;
                if progress >= 1.0 {
                    self.card_scroll = self.card_scroll_target;
                }
                changed = true;
            }
            let mut finished_scroll_animations = Vec::new();
            for (item_id, animation) in &self.card_scroll_animations {
                let elapsed = now.saturating_duration_since(animation.started).as_millis() as f32;
                let duration = config::CLIPBOARD_SCROLL_MS as f32;
                let progress = (elapsed / duration).clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - progress).powi(3);
                let scroll = animation.from * (1.0 - eased);
                self.card_scroll_offsets.insert(item_id.clone(), scroll);
                changed = true;
                if progress >= 1.0 {
                    self.card_scroll_offsets.insert(item_id.clone(), 0.0);
                    finished_scroll_animations.push(item_id.clone());
                }
            }
            for item_id in finished_scroll_animations {
                self.card_scroll_animations.remove(&item_id);
            }
            if self.card_scroll_anchor == self.selected
                && let Some(item_id) = self
                    .visible
                    .get(self.selected)
                    .and_then(|item| self.items.get(*item))
                    .map(|item| item.id.clone())
            {
                self.card_scroll_offsets.insert(item_id, self.card_scroll);
            }
            // Pointer drags move `offset` straight to the target, so they have
            // no easing animation to keep the frame loop awake. Surface the
            // paint invalidation here (the draw pass clears it) or a drag only
            // repaints when an unrelated hover/caret tick happens to fire.
            changed |= std::mem::take(&mut self.dirty);
        }
        if let Some(handle) = self.save_thread.take() {
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                self.save_thread = Some(handle);
            }
        }
        if self.next_save.is_some_and(|deadline| now >= deadline) {
            self.next_save = None;
            if self.save_thread.is_some() {
                // A previous write is still running; keep the event loop free
                // and try again shortly instead of queueing overlapping jobs.
                self.next_save = Some(now + SAVE_RETRY);
            } else {
                self.spawn_save();
            }
        }
        changed
    }

    fn scroll_animating(&self) -> bool {
        self.offset != self.scroll_target
    }

    /// The capture worker's wake fd, added to the WM's poll set.
    pub fn capture_wake_fd(&self) -> Option<RawFd> {
        self.capture_wake.as_ref().map(|fd| fd.as_raw_fd())
    }

    /// Drains pending capture wake tokens. Returns true when at least one
    /// worker signalled, so the caller can force a refresh.
    pub fn drain_capture_wake(&self) -> bool {
        let Some(wake) = &self.capture_wake else {
            return false;
        };
        let mut woke = false;
        loop {
            let mut value: u64 = 0;
            let read = unsafe {
                libc::read(
                    wake.as_raw_fd(),
                    (&mut value as *mut u64).cast(),
                    std::mem::size_of::<u64>(),
                )
            };
            if read != std::mem::size_of::<u64>() as isize {
                // Non-blocking: EAGAIN means the counter is empty.
                break;
            }
            woke = true;
        }
        woke
    }

    pub fn next_tick(&self, now: Instant) -> Option<Instant> {
        let mut next = self.next_save;
        // An INCR stream waits on the requestor; wake once its timeout expires
        // so an abandoned transfer releases its buffered payload.
        for transfer in &self.outgoing {
            let deadline = transfer.started + OUTGOING_TIMEOUT;
            next = Some(next.map_or(deadline, |current| current.min(deadline)));
        }
        if self.capture_rx.is_some() && self.capture_wake.is_none() {
            // Only if the eventfd could not be created (fd exhaustion). A
            // slower fallback still integrates the result without requiring
            // unrelated X traffic.
            let check = now + Duration::from_millis(100);
            next = Some(next.map_or(check, |deadline| deadline.min(check)));
        }
        if let Some(started) = self.capture_started {
            // A worker that never delivers must still be abandoned on time;
            // this is a single deadline, not a polling interval.
            let deadline = started + CAPTURE_TIMEOUT;
            next = Some(next.map_or(deadline, |current| current.min(deadline)));
        }
        if self.active {
            // 60 fps while either easing animation is active.
            if self.scroll_animating()
                || self.card_scroll_animating()
                || !self.card_scroll_animations.is_empty()
                || !self.search_animations.is_empty()
                || self.selection_lift_animating()
                || self
                    .hover_animations
                    .values()
                    .any(|animation| (animation.lift - animation.target).abs() >= 0.001)
            {
                let frame = now + Duration::from_micros(16_667);
                next = Some(next.map_or(frame, |deadline| deadline.min(frame)));
            }
            let elapsed = now.saturating_duration_since(self.caret_base).as_millis();
            let remaining = CARET_BLINK.as_millis() - (elapsed % CARET_BLINK.as_millis());
            let blink = now + Duration::from_millis(remaining as u64);
            next = Some(next.map_or(blink, |deadline| deadline.min(blink)));
        }
        next
    }

    /// Flush any pending history write immediately (restart/shutdown paths,
    /// where the delayed save would otherwise be lost).
    pub fn flush(&mut self) {
        if let Some(handle) = self.save_thread.take() {
            let _ = handle.join();
        }
        if self.next_save.is_some() {
            if let Err(err) = self.save() {
                eprintln!("rwm: clipboard: cannot persist history: {err}");
            }
            self.next_save = None;
        }
    }

    /// Serializes the index on the calling thread and collects only image files
    /// that are not on disk yet. Item ids are unique and never rewritten, so an
    /// existing file already holds those bytes.
    fn save_job(&self) -> Result<Option<SaveJob>> {
        let Some(dir) = &self.cache_dir else {
            return Ok(None);
        };
        let mut images = Vec::new();
        let mut stored = Vec::with_capacity(self.items.len());
        for item in &self.items {
            if let (Some(name), Some(image)) = (&item.image_file, &item.image) {
                let path = dir.join(name);
                if !path.exists() {
                    images.push((path, image.clone()));
                }
            }
            stored.push(item.stored());
        }
        let index = StoredIndex { items: stored };
        Ok(Some(SaveJob {
            dir: dir.clone(),
            images,
            index: serde_json::to_vec_pretty(&index)?,
        }))
    }

    fn save(&self) -> Result {
        match self.save_job()? {
            Some(job) => run_save(job),
            None => Ok(()),
        }
    }

    fn spawn_save(&mut self) {
        match self.save_job() {
            Ok(Some(job)) => {
                self.save_thread = Some(std::thread::spawn(move || {
                    if let Err(err) = run_save(job) {
                        eprintln!("rwm: clipboard: cannot persist history: {err}");
                    }
                }));
            }
            Ok(None) => {}
            Err(err) => eprintln!("rwm: clipboard: cannot prepare history save: {err}"),
        }
    }

    fn hash_of(bytes: &[u8]) -> u64 {
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        hasher.finish()
    }

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    /// Capture the state needed to draw one text card in the GPU path. The
    /// layout is measured at the resting card width and height; the search
    /// animation scales the whole drawing, matching Finder's row transform.
    fn prepare_gpu_card_text(
        &mut self,
        card: &Card,
        card_h: i32,
        base_x: i32,
        base_top: i32,
        selected: bool,
    ) -> Option<GpuCardText> {
        let font_h = self.card_metrics.as_ref()?.font_h.max(1);
        let line_h = font_h + TEXT_LINE_GAP;
        let item_id = self.items[card.item].id.clone();
        let lines = if let Some(lines) = self.text_layout_cache.get(&item_id) {
            std::sync::Arc::clone(lines)
        } else {
            let text = self.items[card.item].text.as_deref().unwrap_or("");
            let metrics = self.card_metrics.as_ref()?;
            let lines = std::sync::Arc::new(wrap_multiline(text, card.w - 2 * TEXT_PAD, metrics));
            if self.text_layout_cache.len() >= TEXT_LAYOUT_CACHE_MAX {
                self.text_layout_cache.clear();
            }
            self.text_layout_cache
                .insert(item_id.clone(), std::sync::Arc::clone(&lines));
            lines
        };
        // The active card uses the in-flight value; other cards retain their
        // own position rather than inheriting it or snapping to the top.
        let scroll = if selected && self.card_scroll_anchor == self.selected {
            self.card_scroll
        } else {
            self.card_scroll_offsets
                .get(&item_id)
                .copied()
                .unwrap_or(0.0)
        };
        let area_h = (card_h - 2 * TEXT_PAD).max(1);
        let max_scroll = (lines.len() as i32 * line_h - area_h).max(0);
        let mut scroll = scroll;
        if selected && self.card_scroll_anchor == self.selected {
            let max_scroll = max_scroll as f32;
            if self.card_scroll_target > max_scroll {
                self.card_scroll_from = self.card_scroll.min(max_scroll);
                self.card_scroll_target = max_scroll;
                self.card_scroll_started = Instant::now();
            }
            self.card_scroll = self.card_scroll.min(max_scroll);
            self.card_scroll_offsets
                .insert(item_id.clone(), self.card_scroll);
            scroll = self.card_scroll;
        }
        let scroll = scroll.clamp(0.0, max_scroll as f32).round() as i32;
        Some(GpuCardText {
            item_id,
            lines,
            scroll,
            base_x,
            base_top,
            line_h,
            font_h,
            text_w: card.w - 2 * TEXT_PAD,
        })
    }

    /// Render the rounded panel, card backings, images, GL text and borders
    /// into the EGL pixmap. The finished GL surface is then composited under
    /// the XRender text/caret layer and copied to the popup window once.
    fn draw_gpu_layer(&mut self, w: u32, h: u32) -> Result {
        let panel = if let Some(panel) = self.gpu_panel_cache.get(&(w, h)) {
            std::sync::Arc::clone(panel)
        } else {
            let base = Self::rounded_surface(
                &mut self.surface_cache,
                w,
                h,
                20,
                scheme_background_argb(1.0),
            );
            let panel = std::sync::Arc::new(fade_panel_argb(&base, w, h));
            self.gpu_panel_cache
                .insert((w, h), std::sync::Arc::clone(&panel));
            panel
        };

        let (cards, _) = self.layout();
        let viewport_left = CARD_EDGE;
        let viewport_right = CARD_EDGE + Self::card_clip_width();
        let y = config::CLIPBOARD_SEARCH_H;
        let card_h = Self::card_h();
        let selected_item = self
            .is_active()
            .then(|| self.visible.get(self.selected).copied())
            .flatten();
        let search_overhang = (card_h as f32 * 0.15).ceil() as i32;
        let now = Instant::now();
        let mut draw_cards = Vec::with_capacity(cards.len() + self.search_animations.len());
        // Finder draws the outgoing rows first and the new rows on top
        // (`filter_active` is painted in two passes). Keep that order so the
        // leaving card's blur never sits over the card that replaces it.
        for animation in self
            .search_animations
            .iter()
            .filter(|animation| animation.outgoing)
        {
            let pose = animation.pose(now);
            if pose.alpha > 0.001 {
                draw_cards.push((animation.card, None, pose));
            }
        }
        // Index the incoming animations once; the per-card linear scan was
        // O(cards x animations) on every animated frame.
        let incoming: HashMap<(usize, bool), SearchPose> = self
            .search_animations
            .iter()
            .filter(|animation| !animation.outgoing)
            .map(|animation| {
                (
                    (animation.card.item, animation.card.image),
                    animation.pose(now),
                )
            })
            .collect();
        for (index, card) in cards.iter().enumerate() {
            let pose = incoming
                .get(&(card.item, card.image))
                .copied()
                .unwrap_or(SearchPose {
                    x: (card.x - self.offset) as f32,
                    alpha: 1.0,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    blur: 0.0,
                });
            draw_cards.push((*card, Some(index), pose));
        }
        draw_cards.sort_by_key(|(card, index, _)| {
            usize::from(
                *index == self.hovered_card
                    || (self.keyboard_selection && selected_item == Some(card.item))
                    || index.is_some_and(|index| {
                        self.selection_lifts
                            .get(&index)
                            .is_some_and(|animation| animation.lift > 0.001)
                    }),
            )
        });

        let clip_top = (y - HOVER_LIFT.ceil() as i32 - search_overhang).max(0);
        let clip_bottom = (y + card_h + search_overhang).min(config::CLIPBOARD_HEIGHT);
        let mut card_layers = Vec::with_capacity(draw_cards.len());
        for (card, card_index, pose) in draw_cards {
            let draw_w = (card.w as f32 * pose.scale_x).round().max(1.0) as i32;
            let draw_h = Self::rendered_card_h(card_h, pose.scale_y);
            let draw_x = pose.x.round() as i32 - (draw_w - card.w) / 2;
            let hover_lift = card_index
                .and_then(|index| self.hover_animations.get(&index))
                .map_or(0.0, |animation| animation.lift)
                .max(
                    card_index
                        .and_then(|index| self.selection_lifts.get(&index))
                        .map_or(0.0, |animation| animation.lift),
                );
            let draw_y = y - hover_lift.round() as i32 - (draw_h - card_h) / 2;
            // No horizontal mask at the main window edges: cards can scroll past
            // the viewport bounds. Keep vertical clip for search overhang.
            let clip_left = 0;
            let clip_right = config::CLIPBOARD_WIDTH;
            if draw_x + draw_w <= clip_left || draw_x >= clip_right {
                continue;
            }

            let nominal_w = card.w.max(1);
            let nominal_h = card_h.max(1);
            let content_nominal_h = if card.image {
                card.image_h.max(1)
            } else {
                nominal_h
            };
            // Bake the card shape once per entry and scale it on the GPU. The
            // search animation changes size and opacity every frame, so
            // generating a fresh rounded surface for each frame was the main
            // cause of stutter when several entries moved together.
            let backing = Self::rounded_surface(
                &mut self.surface_cache,
                nominal_w as u32,
                nominal_h as u32,
                20,
                scheme_card_argb(1.0),
            );
            let highlighted = (self.keyboard_selection && selected_item == Some(card.item))
                || card_index.is_some_and(|index| self.hovered_card == Some(index));
            let border = Self::rounded_border_surface(
                &mut self.surface_cache,
                nominal_w as u32,
                nominal_h as u32,
                20,
                card_border_argb(highlighted, 1.0),
            );
            let image = if card.image {
                let Some(item) = self.items.get(card.item) else {
                    continue;
                };
                let key = (item.id.clone(), nominal_w, content_nominal_h);
                if !self.image_cache.contains_key(&key) {
                    if let Some(bytes) = &item.image
                        && let Some(pixels) =
                            image_pixels(bytes, nominal_w as u32, content_nominal_h as u32, 20)
                    {
                        if self.image_cache.len() >= IMAGE_CACHE_MAX {
                            self.image_cache.clear();
                        }
                        self.image_cache
                            .insert(key.clone(), std::sync::Arc::new(pixels));
                    }
                }
                self.image_cache.get(&key).map(std::sync::Arc::clone)
            } else {
                None
            };
            let item_id = self.items[card.item].id.clone();
            let (text, max_scroll, card_scroll) =
                if !card.image && self.gl_font.is_some() && self.card_metrics.is_some() {
                    let base_x = pose.x.round() as i32;
                    let base_top = y - hover_lift.round() as i32;
                    let selected = selected_item == Some(card.item);
                    let text =
                        self.prepare_gpu_card_text(&card, card_h, base_x, base_top, selected);
                    let (max_scroll, card_scroll) = if let Some(t) = &text {
                        let area_h = (card_h - 2 * TEXT_PAD).max(1) as f32;
                        let content_h = (t.lines.len() as i32 * t.line_h) as f32;
                        ((content_h - area_h).max(0.0), t.scroll as f32)
                    } else {
                        (0.0, 0.0)
                    };
                    (text, max_scroll, card_scroll)
                } else {
                    (None, 0.0, 0.0)
                };
            let content_h = if card.image { card.image_h } else { card_h };
            card_layers.push(CardLayer {
                clip_left,
                clip_top,
                clip_w: clip_right - clip_left,
                clip_h: clip_bottom - clip_top,
                draw_x,
                draw_y,
                draw_w,
                draw_h,
                backing,
                border,
                image,
                text,
                pose,
                card_w: card.w,
                item_id,
                max_scroll,
                card_scroll,
                content_h,
            });
        }

        let content_w_raw = self.layout().1;
        let content_w = content_w_raw.max(1) as f32;
        let strip_visible = Self::card_clip_width().max(1) as f32;
        let surface = self
            .gpu_surface
            .as_mut()
            .ok_or("clipboard EGL surface is unavailable")?;
        surface.make_current()?;
        let c = gl_compat()?;
        unsafe {
            gl::Viewport(0, 0, w as GLsizei, h as GLsizei);
            gl::Disable(gl::SCISSOR_TEST);
            gl::Disable(gl::TEXTURE_2D);
            gl::ClearColor(0.0, 0.0, 0.0, 0.0);
            gl::Clear(gl::COLOR_BUFFER_BIT);
            c.matrix_mode(0x1701); // GL_PROJECTION
            c.load_identity();
            c.ortho(0.0, w as f64, h as f64, 0.0, -1.0, 1.0);
            c.matrix_mode(0x1700); // GL_MODELVIEW
            c.load_identity();
        }

        let panel_texture = gpu_texture_cached(&mut self.gpu_texture_cache, &panel, w, h);
        draw_gpu_texture(c, panel_texture, 0, 0, w as i32, h as i32);
        for CardLayer {
            clip_left,
            clip_top,
            clip_w,
            clip_h,
            draw_x,
            draw_y,
            draw_w,
            draw_h,
            backing,
            border,
            image,
            text,
            pose,
            card_w,
            item_id: _,
            max_scroll,
            card_scroll,
            content_h,
        } in card_layers
        {
            unsafe {
                gl::Enable(gl::SCISSOR_TEST);
                gl::Scissor(clip_left, h as i32 - clip_top - clip_h, clip_w, clip_h);
            }
            let nominal_w = card_w.max(1) as u32;
            let nominal_h = card_h.max(1) as u32;
            // Shadow for lifted/hovered cards. Lift is inferred from draw_y
            // relative to the resting y.
            let rest_y = y - (draw_h - card_h) / 2;
            let lift = (rest_y - draw_y).max(0) as f32;
            if lift > 0.5 && pose.alpha > 0.01 {
                // Small, dark shadow: inset source so blur falls off outward
                // (dark center -> transparent edge), not inverted.
                let shadow_alpha = (lift / HOVER_LIFT * 0.90 * pose.alpha).clamp(0.0, 0.90);
                let inset = 4i32;
                let sw = (nominal_w as i32 - inset * 2).max(1);
                let sh = (nominal_h as i32 - inset * 2).max(1);
                let shadow = Self::rounded_surface(
                    &mut self.surface_cache,
                    sw as u32,
                    sh as u32,
                    18,
                    pack_premultiplied(0, 0, 0, (shadow_alpha * 255.0).round() as u8),
                );
                let shadow_tex =
                    gpu_texture_cached(&mut self.gpu_texture_cache, &shadow, sw as u32, sh as u32);
                let sx = draw_x + (inset as f32 * pose.scale_x).round() as i32;
                let sy = draw_y
                    + (inset as f32 * pose.scale_y).round() as i32
                    + (lift * 0.35 * pose.scale_y).round() as i32;
                let ssw = (sw as f32 * pose.scale_x).round() as i32;
                let ssh = (sh as f32 * pose.scale_y).round() as i32;
                unsafe { gl::Disable(gl::SCISSOR_TEST) };
                let mut shadow_drawn = false;
                if let Some(bloom) = self.bloom.as_mut() {
                    let blur = 8.0f32;
                    let blur_pad = (blur * 4.0).ceil() as i32;
                    let buf_w = sw as u32 + blur_pad as u32 * 2;
                    let buf_h = sh as u32 + blur_pad as u32 * 2;
                    let bpx = blur_pad as f32 * pose.scale_x;
                    let bpy = blur_pad as f32 * pose.scale_y;
                    shadow_drawn = bloom
                        .render_local(
                            surface.framebuffer(),
                            w,
                            h,
                            buf_w,
                            buf_h,
                            sx as f32 - bpx,
                            sy as f32 - bpy,
                            ssw as f32 + bpx * 2.0,
                            ssh as f32 + bpy * 2.0,
                            blur,
                            1.0,
                            || {
                                draw_gpu_texture_alpha(
                                    c, shadow_tex, blur_pad, blur_pad, sw, sh, 1.0,
                                )
                            },
                        )
                        .unwrap_or(false);
                }
                if !shadow_drawn {
                    draw_gpu_texture_alpha(c, shadow_tex, sx, sy, ssw, ssh, 1.0);
                }
                unsafe {
                    gl::Enable(gl::SCISSOR_TEST);
                    gl::Scissor(clip_left, h as i32 - clip_top - clip_h, clip_w, clip_h);
                }
            }
            let backing_texture =
                gpu_texture_cached(&mut self.gpu_texture_cache, &backing, nominal_w, nominal_h);
            draw_gpu_texture_alpha(
                c,
                backing_texture,
                draw_x,
                draw_y,
                draw_w,
                draw_h,
                pose.alpha,
            );
            if let Some(image) = image {
                let content_nominal_h = content_h.max(1) as u32;
                let image_texture = gpu_texture_cached(
                    &mut self.gpu_texture_cache,
                    &image,
                    nominal_w,
                    content_nominal_h,
                );
                let draw_content_h = (draw_h as f32 * content_h as f32 / card_h as f32)
                    .round()
                    .max(1.0) as i32;
                let draw_content_y = draw_y + (draw_h - draw_content_h) / 2;
                let mut drawn = false;
                if pose.blur > 0.05
                    && let Some(bloom) = self.bloom.as_mut()
                {
                    // Pad the local blur buffer so the blur kernel can spread
                    // beyond the image edges instead of being clamped to a sharp
                    // rectangle. Disable scissor during the composite so the
                    // spread is not cut off.
                    let blur = pose.blur * (SEARCH_IMAGE_BLUR / SEARCH_TEXT_BLUR);
                    let pad = (blur * 3.0).ceil() as i32 + 2;
                    let buf_w = nominal_w + pad as u32 * 2;
                    let buf_h = content_nominal_h + pad as u32 * 2;
                    let pad_x = pad as f32 * pose.scale_x;
                    let pad_y = pad as f32 * (draw_content_h as f32 / content_h.max(1) as f32);
                    unsafe { gl::Disable(gl::SCISSOR_TEST) };
                    drawn = bloom.render_local(
                        surface.framebuffer(),
                        w,
                        h,
                        buf_w,
                        buf_h,
                        draw_x as f32 - pad_x,
                        draw_content_y as f32 - pad_y,
                        draw_w as f32 + pad_x * 2.0,
                        draw_content_h as f32 + pad_y * 2.0,
                        blur,
                        1.0,
                        || {
                            draw_gpu_texture_alpha(
                                c,
                                image_texture,
                                pad,
                                pad,
                                nominal_w as i32,
                                content_nominal_h as i32,
                                pose.alpha,
                            )
                        },
                    )?;
                    unsafe {
                        gl::Enable(gl::SCISSOR_TEST);
                        gl::Scissor(clip_left, h as i32 - clip_top - clip_h, clip_w, clip_h);
                    }
                }
                if !drawn {
                    draw_gpu_texture_alpha(
                        c,
                        image_texture,
                        draw_x,
                        draw_content_y,
                        draw_w,
                        draw_content_h,
                        pose.alpha,
                    );
                }
            }
            if let Some(text) = text {
                // No top/bottom text mask: clip only to card horizontal bounds.
                let inset_x = (TEXT_PAD as f32 * pose.scale_x).round().max(0.0) as i32;
                let text_left = (draw_x + inset_x).max(clip_left);
                let text_top = draw_y.max(clip_top);
                let text_right = (draw_x + draw_w - inset_x).min(clip_left + clip_w);
                let text_bottom = (draw_y + draw_h).min(clip_top + clip_h);
                let text_w = text_right - text_left;
                let text_h = text_bottom - text_top;
                if text_w > 0 && text_h > 0 {
                    unsafe {
                        gl::Scissor(text_left, h as i32 - text_top - text_h, text_w, text_h);
                    }
                    if let Some(font) = self.gl_font.as_ref() {
                        let text_key = (text.item_id.clone(), text.scroll, card_w, card_h.max(1));
                        if let Some(text_texture) = card_text_texture(
                            &mut self.text_texture_cache,
                            c,
                            font,
                            surface.framebuffer(),
                            w,
                            h,
                            text_key,
                            &text,
                            card_w,
                            card_h.max(1),
                        ) {
                            let cx = draw_x as f32 + draw_w as f32 / 2.0;
                            let cy = draw_y as f32 + draw_h as f32 / 2.0;
                            let card_x = (cx - card_w as f32 / 2.0).round() as i32;
                            let card_y = (cy - card_h as f32 / 2.0).round() as i32;
                            let draw_text = |c: &CompatGl, alpha: f32| {
                                c.push_matrix();
                                c.translatef(cx, cy, 0.0);
                                c.scalef(pose.scale_x, pose.scale_y, 1.0);
                                c.translatef(-cx, -cy, 0.0);
                                draw_fbo_texture_alpha(
                                    c,
                                    text_texture,
                                    card_x,
                                    card_y,
                                    card_w.max(1),
                                    card_h.max(1),
                                    alpha,
                                );
                                c.pop_matrix();
                            };
                            let mut drawn = false;
                            if pose.blur > 0.001
                                && let Some(bloom) = self.bloom.as_mut()
                            {
                                // Blur the baked text texture in a card-sized local
                                // buffer, then composite it scaled to the animated
                                // card rect. This keeps blur quality while avoiding
                                // full-frame bloom passes per animating card.
                                drawn = bloom.render_local(
                                    surface.framebuffer(),
                                    w,
                                    h,
                                    nominal_w,
                                    nominal_h,
                                    draw_x as f32,
                                    draw_y as f32,
                                    draw_w as f32,
                                    draw_h as f32,
                                    pose.blur,
                                    1.0,
                                    || {
                                        draw_fbo_texture_alpha(
                                            c,
                                            text_texture,
                                            0,
                                            0,
                                            nominal_w as i32,
                                            nominal_h as i32,
                                            pose.alpha,
                                        )
                                    },
                                )?;
                            }
                            if !drawn {
                                draw_text(c, pose.alpha);
                            }
                        }
                    }
                    unsafe {
                        gl::Scissor(clip_left, h as i32 - clip_top - clip_h, clip_w, clip_h);
                    }
                }
            }
            let border_texture =
                gpu_texture_cached(&mut self.gpu_texture_cache, &border, nominal_w, nominal_h);
            draw_gpu_texture_alpha(
                c,
                border_texture,
                draw_x,
                draw_y,
                draw_w,
                draw_h,
                pose.alpha,
            );

            // Vertical scrollbar inside text entry: only on hovered card.
            let is_hovered = self.pointer_pos.is_some_and(|(px, py)| {
                px >= draw_x && px < draw_x + draw_w && py >= draw_y && py < draw_y + draw_h
            });
            if max_scroll > 0.5 && is_hovered {
                let sb_w = 3;
                let inset = 8;
                let sb_x = draw_x + draw_w - inset - sb_w;
                let sb_y = draw_y + inset;
                let sb_h = (draw_h - inset * 2).max(1);
                unsafe { gl::Disable(gl::SCISSOR_TEST) };
                draw_scrollbar_gpu(
                    c,
                    sb_x,
                    sb_y,
                    sb_w,
                    sb_h,
                    max_scroll + sb_h as f32,
                    sb_h as f32,
                    card_scroll,
                    pose.alpha * 0.85,
                    false,
                );
                unsafe {
                    gl::Enable(gl::SCISSOR_TEST);
                    gl::Scissor(clip_left, h as i32 - clip_top - clip_h, clip_w, clip_h);
                }
            }
        }
        // Horizontal scrollbar for strip: show when hovering area, dragging, or scrolling.
        let hsb_h = 3;
        let hsb_pad = 12;
        let hsb_x = hsb_pad;
        let hsb_y = config::CLIPBOARD_HEIGHT - hsb_h - 4;
        let hsb_w = config::CLIPBOARD_WIDTH - hsb_pad * 2;
        let hsb_hover = self.pointer_pos.is_some_and(|(px, py)| {
            px >= hsb_x - 4
                && px < hsb_x + hsb_w + 4
                && py >= hsb_y - 6
                && py < config::CLIPBOARD_HEIGHT
        });
        let strip_scrolling = self.offset != self.scroll_target || self.drag.is_some();
        if content_w > strip_visible + 1.0 && (hsb_hover || strip_scrolling) {
            unsafe { gl::Disable(gl::SCISSOR_TEST) };
            draw_scrollbar_gpu(
                c,
                hsb_x,
                hsb_y,
                hsb_w,
                hsb_h,
                content_w,
                strip_visible,
                self.offset as f32,
                0.7,
                true,
            );
        }
        unsafe { gl::Disable(gl::SCISSOR_TEST) };
        surface.finish()?;
        Ok(())
    }

    pub fn draw(
        &mut self,
        metrics: &Metrics,
        _screen: i32,
        visual: *mut Visual,
        win: u64,
        clock_text: &str,
    ) -> Result {
        if self.drw.is_none() {
            return Ok(());
        }
        let w = config::CLIPBOARD_WIDTH as u32;
        let h = config::CLIPBOARD_HEIGHT as u32;
        let use_gpu = self.gpu_surface.is_some() && !visual.is_null();
        if use_gpu {
            self.draw_gpu_layer(w, h)?;
        }
        {
            let drw = self.drw.as_mut().unwrap();
            drw.resize(w, h);
            drw.clear();
            if use_gpu {
                let picture = self.gpu_surface.as_ref().unwrap().picture();
                drw.blend_picture_into_frame(picture, w, h);
            } else if !visual.is_null() {
                let panel = Self::rounded_surface(
                    &mut self.surface_cache,
                    w,
                    h,
                    20,
                    scheme_background_argb(1.0),
                );
                drw.composite_argb_faded(&panel, w, h, 3);
            }
        }
        self.draw_top_band(metrics, clock_text);
        // The GPU layer already paints every card: backing, image, GL text and
        // border. Only run the XRender card pass when GL text is unavailable.
        if !(use_gpu && self.gl_font.is_some() && self.card_metrics.is_some()) {
            self.draw_cards(metrics, use_gpu);
        }

        {
            let drw = self.drw.as_mut().unwrap();
            if visual.is_null() {
                drw.map(win, w, h);
            } else {
                drw.present_picture(drw.picture(), win, visual, w, h);
            }
        }
        self.dirty = false;
        Ok(())
    }

    fn draw_top_band(&mut self, metrics: &Metrics, clock_text: &str) {
        let drw = self.drw.as_mut().unwrap();
        let band = config::CLIPBOARD_SEARCH_H;
        let font_h = metrics.font_h.max(1);
        let available = Self::clip_width().max(1);
        let text_height = font_h.min(band);
        let text_y = (band - text_height) / 2;

        if self.query.is_empty() {
            // Show the live clock as the idle placeholder, exactly like Finder's
            // empty-query prompt; typing switches this band to the search input.
            let width = metrics.text_width(clock_text);
            let x = PANEL_EDGE
                + if width < available {
                    (available - width) / 2
                } else {
                    0
                };
            let visible = truncate_line(clock_text, available, metrics);
            drw.text_transparent(
                metrics,
                x,
                text_y,
                available,
                text_height,
                0,
                &visible,
                scheme_title().fg,
            );
            return;
        }

        // Keep the caret visible, as Finder's query viewport does.
        let caret_width = metrics.text_width(&self.query[..self.cursor.min(self.query.len())]);
        while self.view_start < self.cursor {
            let next = Self::cursor_next(&self.query, self.view_start);
            let width =
                metrics.text_width(&self.query[self.view_start..self.cursor.min(self.query.len())]);
            if width + 8 >= available && caret_width > available {
                self.view_start = next;
            } else {
                break;
            }
        }
        let suffix = &self.query[self.view_start.min(self.query.len())..];
        let visible_end = fit_prefix(suffix, available, &mut |s| metrics.text_width(s));
        let visible = &suffix[..visible_end];
        let visible_width = metrics.text_width(visible).max(0);
        let query_x = PANEL_EDGE
            + if visible_width < available {
                (available - visible_width) / 2
            } else {
                0
            };
        drw.text_transparent(
            metrics,
            query_x,
            text_y,
            visible_width,
            text_height,
            0,
            visible,
            scheme_title().fg,
        );

        if self.caret_visible {
            let caret_local =
                metrics.text_width(&self.query[self.view_start..self.cursor.min(self.query.len())]);
            let caret_x = query_x + caret_local;
            if caret_x >= PANEL_EDGE && caret_x < PANEL_EDGE + available {
                let caret = Self::rounded_surface(
                    &mut self.surface_cache,
                    2,
                    text_height as u32,
                    1,
                    0xffffffff,
                );
                self.drw.as_ref().unwrap().composite_argb(
                    &caret,
                    2,
                    text_height as u32,
                    caret_x,
                    text_y,
                );
            }
        }
    }

    fn draw_cards(&mut self, metrics: &Metrics, gpu_rendered: bool) {
        let (cards, _) = self.layout();
        let viewport_left = CARD_EDGE;
        let viewport_right = CARD_EDGE + Self::card_clip_width();
        let y = config::CLIPBOARD_SEARCH_H;
        let card_h = Self::card_h();
        let radius = 20;
        let active = self.is_active();
        let search_overhang = (card_h as f32 * 0.15).ceil() as i32;
        let selected_item = active
            .then(|| self.visible.get(self.selected).copied())
            .flatten();
        let text_metrics = self.card_metrics.as_ref().unwrap_or(metrics);
        let now = Instant::now();
        let mut draw_cards = Vec::with_capacity(cards.len() + self.search_animations.len());
        // Finder draws the outgoing rows first and the new rows on top
        // (`filter_active` is painted in two passes). Keep that order so the
        // leaving card's blur never sits over the card that replaces it.
        for animation in self
            .search_animations
            .iter()
            .filter(|animation| animation.outgoing)
        {
            let pose = animation.pose(now);
            if pose.alpha > 0.001 {
                draw_cards.push((animation.card, None, pose));
            }
        }
        // Index the incoming animations once; the per-card linear scan was
        // O(cards x animations) on every animated frame.
        let incoming: HashMap<(usize, bool), SearchPose> = self
            .search_animations
            .iter()
            .filter(|animation| !animation.outgoing)
            .map(|animation| {
                (
                    (animation.card.item, animation.card.image),
                    animation.pose(now),
                )
            })
            .collect();
        for (index, card) in cards.iter().enumerate() {
            let pose = incoming
                .get(&(card.item, card.image))
                .copied()
                .unwrap_or(SearchPose {
                    x: (card.x - self.offset) as f32,
                    alpha: 1.0,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    blur: 0.0,
                });
            draw_cards.push((*card, Some(index), pose));
        }
        draw_cards.sort_by_key(|(card, index, _)| {
            usize::from(
                *index == self.hovered_card
                    || (self.keyboard_selection && selected_item == Some(card.item))
                    || index.is_some_and(|index| {
                        self.selection_lifts
                            .get(&index)
                            .is_some_and(|animation| animation.lift > 0.001)
                    }),
            )
        });
        let clip_top = (y - HOVER_LIFT.ceil() as i32 - search_overhang).max(0);
        let clip_bottom = (y + card_h + search_overhang).min(config::CLIPBOARD_HEIGHT);
        for (card, card_index, pose) in draw_cards {
            let x = pose.x.round() as i32;
            let selected = active && selected_item == Some(card.item);
            let highlighted = (selected && self.keyboard_selection)
                || card_index.is_some_and(|index| self.hovered_card == Some(index));
            let hover_lift = card_index
                .and_then(|index| self.hover_animations.get(&index))
                .map_or(0.0, |animation| animation.lift)
                .max(
                    card_index
                        .and_then(|index| self.selection_lifts.get(&index))
                        .map_or(0.0, |animation| animation.lift),
                );
            let draw_w = (card.w as f32 * pose.scale_x).round().max(1.0) as i32;
            let draw_h = Self::rendered_card_h(card_h, pose.scale_y);
            let draw_x = x - (draw_w - card.w) / 2;
            let draw_y = y - hover_lift.round() as i32 - (draw_h - card_h) / 2;
            // No horizontal mask at main window edges; only vertical clip.
            let clip_left = 0;
            let clip_right = config::CLIPBOARD_WIDTH;
            if draw_x + draw_w <= clip_left || draw_x >= clip_right {
                continue;
            }
            self.drw.as_ref().unwrap().clip_rect(
                clip_left,
                clip_top,
                clip_right - clip_left,
                clip_bottom - clip_top,
            );
            if !gpu_rendered {
                let card_pixels = Self::rounded_surface(
                    &mut self.surface_cache,
                    draw_w as u32,
                    draw_h as u32,
                    radius,
                    scheme_card_argb(pose.alpha),
                );
                self.drw.as_ref().unwrap().composite_argb(
                    &card_pixels,
                    draw_w as u32,
                    draw_h as u32,
                    draw_x,
                    draw_y,
                );
            }
            if card.image {
                if gpu_rendered {
                    continue;
                }
                let content_h = card.image_h.max(1);
                let draw_content_h = (draw_h as f32 * content_h as f32 / card_h as f32)
                    .round()
                    .max(1.0) as i32;
                let draw_content_y = draw_y + (draw_h - draw_content_h) / 2;
                let item = &self.items[card.item];
                let key = (item.id.clone(), draw_w, draw_content_h);
                if !self.image_cache.contains_key(&key) {
                    if let Some(bytes) = &item.image {
                        if let Some(pixels) = image_pixels(
                            bytes,
                            draw_w.max(1) as u32,
                            draw_content_h.max(1) as u32,
                            radius,
                        ) {
                            if self.image_cache.len() >= IMAGE_CACHE_MAX {
                                self.image_cache.clear();
                            }
                            self.image_cache
                                .insert(key.clone(), std::sync::Arc::new(pixels));
                        }
                    }
                }
                if let Some(pixels) = self.image_cache.get(&key) {
                    if pose.alpha >= 0.999 && pose.blur <= 0.001 {
                        self.drw.as_ref().unwrap().composite_argb(
                            pixels,
                            draw_w.max(1) as u32,
                            draw_content_h.max(1) as u32,
                            draw_x,
                            draw_content_y,
                        );
                    } else {
                        let animated = soften_argb(
                            pixels,
                            draw_w.max(1) as u32,
                            draw_content_h.max(1) as u32,
                            pose.blur,
                            pose.alpha,
                        );
                        self.drw.as_ref().unwrap().composite_argb(
                            &animated,
                            draw_w.max(1) as u32,
                            draw_content_h.max(1) as u32,
                            draw_x,
                            draw_content_y,
                        );
                    }
                }
            } else {
                if gpu_rendered && self.gl_font.is_some() && self.card_metrics.is_some() {
                    // draw_gpu_layer already rendered this card's text through
                    // the shared Finder glyph/bloom path.
                    continue;
                }
                let font_h = text_metrics.font_h.max(1);
                let line_h = font_h + TEXT_LINE_GAP;
                let item_id = self.items[card.item].id.clone();
                if !self.text_layout_cache.contains_key(&item_id) {
                    let text = self.items[card.item].text.as_deref().unwrap_or("");
                    let lines = wrap_multiline(text, card.w - 2 * TEXT_PAD, text_metrics);
                    if self.text_layout_cache.len() >= TEXT_LAYOUT_CACHE_MAX {
                        self.text_layout_cache.clear();
                    }
                    self.text_layout_cache
                        .insert(item_id.clone(), std::sync::Arc::new(lines));
                }
                let lines = self.text_layout_cache.get(&item_id).unwrap();
                // The active card uses the in-flight value; other cards retain
                // their own position rather than inheriting it or snapping to
                // the top when hover moves away.
                let scroll = if selected && self.card_scroll_anchor == self.selected {
                    self.card_scroll
                } else {
                    self.card_scroll_offsets
                        .get(&item_id)
                        .copied()
                        .unwrap_or(0.0)
                };
                let area_h = (draw_h - 2 * TEXT_PAD).max(1);
                let max_scroll = (lines.len() as i32 * line_h - area_h).max(0);
                if selected && self.card_scroll_anchor == self.selected {
                    let max_scroll = max_scroll as f32;
                    if self.card_scroll_target > max_scroll {
                        self.card_scroll_from = self.card_scroll.min(max_scroll);
                        self.card_scroll_target = max_scroll;
                        self.card_scroll_started = Instant::now();
                    }
                    self.card_scroll = self.card_scroll.min(max_scroll);
                    self.card_scroll_offsets
                        .insert(item_id.clone(), self.card_scroll);
                }
                let scroll = scroll.clamp(0.0, max_scroll as f32).round() as i32;
                let text_x = draw_x + TEXT_PAD;
                let text_w = draw_w - 2 * TEXT_PAD;
                let text_top = draw_y;
                let text_bottom = draw_y + draw_h;
                let visible_text_left = text_x.max(clip_left);
                let visible_text_top = text_top.max(clip_top);
                let visible_text_right = (text_x + text_w).min(clip_right);
                let visible_text_bottom = text_bottom.min(clip_bottom);
                self.drw.as_ref().unwrap().clip_rect(
                    visible_text_left,
                    visible_text_top,
                    (visible_text_right - visible_text_left).max(0),
                    (visible_text_bottom - visible_text_top).max(0),
                );
                for (line_index, line) in lines.iter().enumerate() {
                    let line_y = draw_y + TEXT_PAD + line_index as i32 * line_h - scroll;
                    // No top/bottom text mask: allow lines to be visible up to the
                    // full card bounds.
                    if line_y + font_h <= text_top {
                        continue;
                    }
                    if line_y >= text_bottom {
                        break;
                    }
                    if pose.blur > 0.05 && pose.alpha > 0.001 {
                        let spread = pose.blur.round().clamp(1.0, 2.0) as i32;
                        let ghost_alpha = pose.alpha * pose.blur / SEARCH_TEXT_BLUR * 0.12;
                        let ghost = [1.0, 1.0, 1.0, ghost_alpha];
                        for (dx, dy) in [(-spread, 0), (spread, 0), (0, -spread), (0, spread)] {
                            self.drw.as_mut().unwrap().text_transparent(
                                text_metrics,
                                text_x + dx,
                                line_y + dy,
                                text_w,
                                font_h,
                                0,
                                line,
                                ghost,
                            );
                        }
                    }
                    self.drw.as_mut().unwrap().text_transparent(
                        text_metrics,
                        text_x,
                        line_y,
                        text_w,
                        font_h,
                        0,
                        line,
                        [1.0, 1.0, 1.0, pose.alpha],
                    );
                }
                self.drw.as_ref().unwrap().clip_rect(
                    clip_left,
                    clip_top,
                    clip_right - clip_left,
                    clip_bottom - clip_top,
                );
            }
            if !gpu_rendered {
                let border = Self::rounded_border_surface(
                    &mut self.surface_cache,
                    draw_w as u32,
                    draw_h as u32,
                    radius,
                    card_border_argb(highlighted, pose.alpha),
                );
                self.drw.as_ref().unwrap().composite_argb(
                    &border,
                    draw_w as u32,
                    draw_h as u32,
                    draw_x,
                    draw_y,
                );
            }
        }
        self.drw.as_ref().unwrap().reset_clip();
    }
}

fn read_bytes(conn: &RustConnection, window: Window, property: Atom) -> Result<Vec<u8>> {
    Ok(conn
        .get_property(
            false,
            window,
            property,
            AtomEnum::ANY,
            0,
            MAX_PROPERTY_ELEMENTS,
        )?
        .reply()?
        .value8()
        .map(Iterator::collect)
        .unwrap_or_default())
}

fn read_atoms(conn: &RustConnection, window: Window, property: Atom) -> Result<Vec<Atom>> {
    Ok(conn
        .get_property(
            false,
            window,
            property,
            AtomEnum::ATOM,
            0,
            MAX_PROPERTY_ELEMENTS,
        )?
        .reply()?
        .value32()
        .map(Iterator::collect)
        .unwrap_or_default())
}

/// Reads the current CLIPBOARD owner on a dedicated X connection. Every
/// blocking wait here stays off the WM connection, so a slow or hung source
/// application can no longer stall pastes, redraws, or input handling.
fn capture_clipboard(atoms: Atoms, time: u32) -> Option<CaptureResult> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let window: Window = conn.generate_id().ok()?;
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        root,
        -8,
        -8,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new(),
    )
    .ok()?;

    let deadline = Instant::now() + CAPTURE_TIMEOUT;
    let mut result = CaptureResult {
        text: None,
        uri: None,
        image: None,
        image_w: None,
        image_h: None,
    };
    let mut wanted = vec![atoms.targets];
    conn.convert_selection(window, atoms.clipboard, atoms.targets, atoms.targets, time)
        .ok()?;
    conn.flush().ok()?;

    while !wanted.is_empty() && Instant::now() < deadline {
        let mut saw_event = false;
        loop {
            let event = match conn.poll_for_event() {
                Ok(Some(event)) => event,
                Ok(None) => break,
                Err(_) => {
                    let _ = conn.destroy_window(window);
                    return None;
                }
            };
            saw_event = true;
            let x11rb::protocol::Event::SelectionNotify(event) = event else {
                continue;
            };
            if event.requestor != window
                || event.selection != atoms.clipboard
                || !wanted.contains(&event.target)
            {
                continue;
            }
            wanted.retain(|target| *target != event.target);
            if event.property == NONE {
                continue;
            }
            if event.target == atoms.targets {
                let Ok(targets) = read_atoms(&conn, window, event.property) else {
                    continue;
                };
                let text_target = [
                    atoms.utf8_string,
                    atoms.text_plain_utf8,
                    atoms.text_plain_utf8_upper,
                    atoms.string,
                ]
                .into_iter()
                .find(|target| targets.contains(target));
                let image_target = [
                    atoms.image_png,
                    atoms.image_jpeg,
                    atoms.image_bmp,
                    atoms.image_gif,
                    atoms.image_webp,
                ]
                .into_iter()
                .find(|target| targets.contains(target));
                let uri_target = targets
                    .contains(&atoms.text_uri_list)
                    .then_some(atoms.text_uri_list);

                let mut requested = Vec::new();
                if let Some(target) = text_target {
                    requested.push(target);
                }
                if let Some(target) = uri_target {
                    requested.push(target);
                }
                if let Some(target) = image_target {
                    requested.push(target);
                }
                for &target in &requested {
                    conn.convert_selection(window, atoms.clipboard, target, target, time)
                        .ok()?;
                }
                conn.flush().ok()?;
                wanted = requested;
            } else {
                let Ok(bytes) = read_bytes(&conn, window, event.property) else {
                    continue;
                };
                if event.target == atoms.text_uri_list {
                    result.uri = Some(bytes);
                } else if [
                    atoms.utf8_string,
                    atoms.text_plain_utf8,
                    atoms.text_plain_utf8_upper,
                    atoms.string,
                ]
                .contains(&event.target)
                {
                    result.text = Some(bytes);
                } else if let Some((png, w, h)) = normalize_image(bytes, event.target, atoms) {
                    result.image = Some(png);
                    result.image_w = Some(w);
                    result.image_h = Some(h);
                }
            }
        }
        if !saw_event {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    let _ = conn.destroy_window(window);
    let _ = conn.flush();
    if result.text.is_none() && result.uri.is_none() && result.image.is_none() {
        None
    } else {
        Some(result)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        let textures: Vec<_> = self
            .gpu_texture_cache
            .values()
            .map(|(texture, _)| *texture)
            .collect();
        if !textures.is_empty() {
            unsafe { gl::DeleteTextures(textures.len() as GLsizei, textures.as_ptr()) };
        }
        self.gpu_texture_cache.clear();
        let text_textures: Vec<_> = self
            .text_texture_cache
            .drain()
            .map(|(_, value)| value)
            .collect();
        if !text_textures.is_empty() {
            unsafe {
                for entry in &text_textures {
                    gl::DeleteFramebuffers(1, &entry.framebuffer);
                    gl::DeleteTextures(1, &entry.texture);
                }
            }
        }
        // Dropping the owner window also releases CLIPBOARD. Another owner can
        // take it immediately; no explicit clear is needed here.
        if self.window != 0 {
            let _ = self;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, text: Option<&str>, image: bool) -> Item {
        Item {
            id: id.to_string(),
            created: 1,
            text: text.map(str::to_string),
            uri: None,
            image: image.then(|| Arc::new(vec![1, 2, 3])),
            image_file: None,
            image_w: image.then_some(16),
            image_h: image.then_some(9),
        }
    }

    fn clipboard_with_text_entries(ids: &[&str]) -> Clipboard {
        let items: Vec<_> = ids.iter().map(|id| item(id, Some("text"), false)).collect();
        let mut clipboard = Clipboard {
            window: 0,
            atoms: Atoms {
                clipboard: 1,
                targets: 2,
                timestamp: 3,
                multiple: 4,
                string: 5,
                utf8_string: 6,
                text_plain_utf8: 7,
                text_plain_utf8_upper: 8,
                text_uri_list: 9,
                image_png: 10,
                image_jpeg: 11,
                image_bmp: 12,
                image_gif: 13,
                image_webp: 14,
                incr: 15,
            },
            candidates: Vec::new(),
            visible: (0..items.len()).collect(),
            items,
            search: SearchEngine::with_paths(None, None),
            cache_dir: None,
            query: String::new(),
            cursor: 0,
            view_start: 0,
            mode: InputMode::Search,
            selected: 0,
            keyboard_selection: false,
            offset: 0,
            scroll_target: 0,
            scroll_from: 0,
            scroll_anchor: Instant::now(),
            card_scroll: 0.0,
            card_scroll_target: 0.0,
            card_scroll_from: 0.0,
            card_scroll_started: Instant::now(),
            card_scroll_anchor: usize::MAX,
            card_scroll_offsets: HashMap::new(),
            card_scroll_animations: HashMap::new(),
            active: true,
            dirty: false,
            drag: None,
            scrollbar_drag: None,
            notice: None,
            capture_rx: None,
            capture_wake: None,
            capture_gen: 0,
            capture_started: None,
            outgoing: Vec::new(),
            owned: None,
            next_id: 0,
            caret_base: Instant::now(),
            caret_visible: true,
            next_save: None,
            save_thread: None,
            drw: None,
            gpu_surface: None,
            gl_font: None,
            bloom: None,
            image_cache: HashMap::new(),
            gpu_texture_cache: HashMap::new(),
            text_texture_cache: HashMap::new(),
            text_layout_cache: HashMap::new(),
            gpu_panel_cache: HashMap::new(),
            surface_cache: HashMap::new(),
            card_metrics: None,
            hovered_card: None,
            hover_animations: HashMap::new(),
            selection_lifts: HashMap::new(),
            search_animations: Vec::new(),
            pointer_pos: None,
            layout_cache: OnceCell::new(),
        };
        clipboard.rebuild_candidates();
        clipboard
    }

    #[test]
    fn keyboard_selection_advances_between_entries() {
        let mut clipboard = clipboard_with_text_entries(&["one", "two"]);

        clipboard.move_selection(1);

        assert_eq!(clipboard.selected, 1);
        assert!(clipboard.keyboard_selection);
    }

    #[test]
    fn cards_are_draggable_but_the_search_bar_is_not() {
        let clipboard = clipboard_with_text_entries(&["one", "two"]);
        let (cards, _) = clipboard.layout();

        assert!(clipboard.draggable_at(cards[0].x + 1, config::CLIPBOARD_SEARCH_H + 1));
        assert!(!clipboard.draggable_at(cards[0].x + 1, config::CLIPBOARD_SEARCH_H - 1));
    }

    #[test]
    fn pointer_outside_the_popup_cannot_hover_the_clipped_card() {
        let mut clipboard = clipboard_with_text_entries(&["one", "two", "three"]);
        let (cards, _) = clipboard.layout();
        let y = config::CLIPBOARD_SEARCH_H + 1;

        // The third card is only half visible, but its laid-out box continues
        // past the popup; hovering out there must not select it.
        assert!(cards[2].x + 1 < Clipboard::card_clip_width() + CARD_EDGE);
        clipboard.motion(config::CLIPBOARD_WIDTH + 5, y, 0);

        assert_eq!(clipboard.hovered_card, None);
        assert_eq!(clipboard.selected, 0);
    }

    #[test]
    fn keyboard_selection_lifts_the_selected_card_and_clears_hover() {
        let mut clipboard = clipboard_with_text_entries(&["one", "two", "three"]);
        let (cards, _) = clipboard.layout();
        let (first_x, second_x) = (cards[0].x, cards[1].x);
        let y = config::CLIPBOARD_SEARCH_H + 1;
        clipboard.motion(second_x + 1, y, 0);
        assert_eq!(clipboard.hovered_card, Some(1));

        clipboard.move_selection(-1);
        assert!(clipboard.keyboard_selection);
        assert_eq!(clipboard.hovered_card, None);
        assert_eq!(clipboard.selected, 0);
        assert_eq!(
            clipboard.selection_lifts.get(&0).unwrap().target,
            HOVER_LIFT
        );
        assert_eq!(clipboard.hover_animations.get(&1).unwrap().target, 0.0);

        let finished = Instant::now() + Duration::from_millis(HOVER_ANIM_MS + 50);
        clipboard.tick(finished);
        assert_eq!(clipboard.selection_lifts.get(&0).unwrap().lift, HOVER_LIFT);
        assert!(!clipboard.selection_lift_animating());

        // The pointer moving again hands the lift back to hover.
        clipboard.motion(first_x + 1, y, 0);
        assert!(!clipboard.keyboard_selection);
        assert_eq!(clipboard.selection_lifts.get(&0).unwrap().target, 0.0);
    }

    #[test]
    fn stale_capture_is_dropped_after_timeout() {
        let mut clipboard = clipboard_with_text_entries(&["one"]);
        let started = Instant::now();
        let (_tx, rx) = mpsc::channel();
        clipboard.capture_rx = Some(rx);
        clipboard.capture_gen = 0;
        clipboard.capture_started = Some(started);
        clipboard.tick(started + CAPTURE_TIMEOUT - Duration::from_millis(1));
        assert!(clipboard.capture_rx.is_some());
        clipboard.tick(started + CAPTURE_TIMEOUT);
        assert!(clipboard.capture_rx.is_none());
        assert!(clipboard.capture_started.is_none());
    }

    #[test]
    fn capture_result_is_added_to_history() {
        let mut clipboard = clipboard_with_text_entries(&[]);
        let (tx, rx) = mpsc::channel();
        clipboard.capture_rx = Some(rx);
        clipboard.capture_gen = 7;
        clipboard.capture_started = Some(Instant::now());
        tx.send((
            7,
            Some(CaptureResult {
                text: Some(b"copied".to_vec()),
                uri: None,
                image: None,
                image_w: None,
                image_h: None,
            }),
        ))
        .unwrap();
        assert!(clipboard.poll_capture(Instant::now()));
        assert_eq!(clipboard.items[0].text.as_deref(), Some("copied"));
        assert!(clipboard.notice.is_some());
        assert!(clipboard.capture_rx.is_none());
        assert!(clipboard.capture_started.is_none());
    }

    #[test]
    fn stale_capture_generation_is_ignored() {
        let mut clipboard = clipboard_with_text_entries(&[]);
        let (tx, rx) = mpsc::channel();
        clipboard.capture_rx = Some(rx);
        clipboard.capture_gen = 8;
        clipboard.capture_started = Some(Instant::now());
        tx.send((
            7,
            Some(CaptureResult {
                text: Some(b"old".to_vec()),
                uri: None,
                image: None,
                image_w: None,
                image_h: None,
            }),
        ))
        .unwrap();
        assert!(!clipboard.poll_capture(Instant::now()));
        assert!(clipboard.items.is_empty());
    }

    #[test]
    fn capture_wake_wakes_the_poll_and_drains_once() {
        let mut clipboard = clipboard_with_text_entries(&[]);
        clipboard.capture_wake = capture_wake_fd();
        assert!(clipboard.capture_wake.is_some());
        assert!(!clipboard.drain_capture_wake());
        signal_capture_wake(clipboard.capture_wake.as_deref());
        assert!(clipboard.drain_capture_wake());
        assert!(!clipboard.drain_capture_wake());
    }

    #[test]
    fn only_property_deletes_continue_an_outgoing_transfer() {
        let mut clipboard = clipboard_with_text_entries(&[]);
        clipboard.outgoing.push(OutgoingTransfer {
            requestor: 42,
            property: 7,
            target: 6,
            data: vec![0; INCR_THRESHOLD + 1],
            offset: 0,
            started: Instant::now(),
            restore_mask: EventMask::NO_EVENT,
        });
        let event = |window, atom, state| PropertyNotifyEvent {
            response_type: xproto::PROPERTY_NOTIFY_EVENT,
            sequence: 0,
            window,
            atom,
            time: 0,
            state,
        };
        assert!(clipboard.wants_property_notify(&event(42, 7, Property::DELETE)));
        assert!(!clipboard.wants_property_notify(&event(42, 7, Property::NEW_VALUE)));
        assert!(!clipboard.wants_property_notify(&event(43, 7, Property::DELETE)));
        assert!(!clipboard.wants_property_notify(&event(42, 8, Property::DELETE)));
    }

    #[test]
    fn arrow_selection_moves_the_lift_between_cards() {
        let mut clipboard = clipboard_with_text_entries(&["one", "two", "three"]);
        clipboard.move_selection(-1);
        assert_eq!(
            clipboard.selection_lifts.get(&0).unwrap().target,
            HOVER_LIFT
        );
        clipboard.move_selection(1);
        assert_eq!(clipboard.selected, 1);
        assert_eq!(clipboard.selection_lifts.get(&0).unwrap().target, 0.0);
        assert_eq!(
            clipboard.selection_lifts.get(&1).unwrap().target,
            HOVER_LIFT
        );

        let mid = Instant::now() + Duration::from_millis(HOVER_ANIM_MS / 2);
        clipboard.tick(mid);
        let raised = clipboard.selection_lifts.get(&1).unwrap().lift;
        assert!(raised > 0.0 && raised < HOVER_LIFT);

        let finished = mid + Duration::from_millis(HOVER_ANIM_MS);
        clipboard.tick(finished);
        assert_eq!(clipboard.selection_lifts.get(&1).unwrap().lift, HOVER_LIFT);
        assert!(!clipboard.selection_lifts.contains_key(&0));
    }

    #[test]
    fn rounded_surface_cache_stays_bounded() {
        let mut filled_cache = HashMap::new();
        let mut border_cache = HashMap::new();
        for color in 0..=SURFACE_CACHE_MAX {
            Clipboard::rounded_surface(&mut filled_cache, 1, 1, 0, color as u32);
            Clipboard::rounded_border_surface(&mut border_cache, 1, 1, 0, color as u32);
        }

        assert_eq!(filled_cache.len(), 1);
        assert_eq!(border_cache.len(), 1);
    }

    #[test]
    fn leaving_a_scrolled_entry_animates_only_that_entry_to_the_top() {
        let mut clipboard = clipboard_with_text_entries(&["one", "two"]);
        clipboard.card_scroll_anchor = 0;
        clipboard.card_scroll = 72.0;
        clipboard.card_scroll_target = 72.0;
        clipboard
            .card_scroll_offsets
            .insert("one".to_string(), 72.0);

        let (cards, _) = clipboard.layout();
        clipboard.motion(cards[1].x + 1, config::CLIPBOARD_SEARCH_H + 1, 0);

        let leaving = clipboard.card_scroll_animations.get("one").unwrap();
        assert_eq!(leaving.from, 72.0);
        assert!(!clipboard.card_scroll_animations.contains_key("two"));
        assert_eq!(clipboard.selected, 1);
        assert_eq!(clipboard.card_scroll, 0.0);

        let finished = leaving.started + Duration::from_millis(config::CLIPBOARD_SCROLL_MS as u64);
        clipboard.tick(finished);
        assert_eq!(clipboard.card_scroll_offsets.get("one"), Some(&0.0));
        assert_eq!(clipboard.card_scroll_offsets.get("two"), Some(&0.0));
        assert!(clipboard.card_scroll_animations.is_empty());
    }

    #[test]
    fn empty_query_keeps_newest_first() {
        let mut clipboard = Clipboard {
            window: 0,
            atoms: Atoms {
                clipboard: 1,
                targets: 2,
                timestamp: 3,
                multiple: 4,
                string: 5,
                utf8_string: 6,
                text_plain_utf8: 7,
                text_plain_utf8_upper: 8,
                text_uri_list: 9,
                image_png: 10,
                image_jpeg: 11,
                image_bmp: 12,
                image_gif: 13,
                image_webp: 14,
                incr: 15,
            },
            items: vec![
                item("new", Some("newest"), false),
                item("old", Some("oldest"), false),
            ],
            candidates: Vec::new(),
            visible: Vec::new(),
            search: SearchEngine::with_paths(None, None),
            cache_dir: None,
            query: String::new(),
            cursor: 0,
            view_start: 0,
            mode: InputMode::Search,
            selected: 0,
            keyboard_selection: false,
            offset: 0,
            scroll_target: 0,
            scroll_from: 0,
            scroll_anchor: Instant::now(),
            card_scroll: 0.0,
            card_scroll_target: 0.0,
            card_scroll_from: 0.0,
            card_scroll_started: Instant::now(),
            card_scroll_anchor: usize::MAX,
            card_scroll_offsets: HashMap::new(),
            card_scroll_animations: HashMap::new(),
            active: false,
            dirty: false,
            drag: None,
            scrollbar_drag: None,
            notice: None,
            capture_rx: None,
            capture_wake: None,
            capture_gen: 0,
            capture_started: None,
            outgoing: Vec::new(),
            owned: None,
            next_id: 0,
            caret_base: Instant::now(),
            caret_visible: true,
            next_save: None,
            save_thread: None,
            drw: None,
            gpu_surface: None,
            gl_font: None,
            bloom: None,
            image_cache: HashMap::new(),
            gpu_texture_cache: HashMap::new(),
            text_texture_cache: HashMap::new(),
            text_layout_cache: HashMap::new(),
            gpu_panel_cache: HashMap::new(),
            surface_cache: HashMap::new(),
            card_metrics: None,
            hovered_card: None,
            hover_animations: HashMap::new(),
            selection_lifts: HashMap::new(),
            search_animations: Vec::new(),
            pointer_pos: None,
            layout_cache: OnceCell::new(),
        };
        clipboard.rebuild_candidates();
        assert_eq!(clipboard.visible, vec![0, 1]);
    }

    #[test]
    fn image_label_is_searchable() {
        let entry = item("image", None, true);
        let candidate = entry.candidate();
        assert_eq!(candidate.label, "image 16x9");
        assert!(candidate.search_text.contains("image 16x9"));
    }

    #[test]
    fn text_cards_use_the_16_by_9_layout_and_eight_pixel_gap() {
        let clipboard = Clipboard {
            window: 0,
            atoms: Atoms {
                clipboard: 1,
                targets: 2,
                timestamp: 3,
                multiple: 4,
                string: 5,
                utf8_string: 6,
                text_plain_utf8: 7,
                text_plain_utf8_upper: 8,
                text_uri_list: 9,
                image_png: 10,
                image_jpeg: 11,
                image_bmp: 12,
                image_gif: 13,
                image_webp: 14,
                incr: 15,
            },
            items: vec![
                item("one", Some("text"), false),
                item("two", Some("text"), false),
                item("three", Some("text"), false),
                item("four", Some("text"), false),
            ],
            candidates: Vec::new(),
            visible: vec![0, 1, 2, 3],
            search: SearchEngine::with_paths(None, None),
            cache_dir: None,
            query: String::new(),
            cursor: 0,
            view_start: 0,
            mode: InputMode::Search,
            selected: 0,
            keyboard_selection: false,
            offset: 0,
            scroll_target: 0,
            scroll_from: 0,
            scroll_anchor: Instant::now(),
            card_scroll: 0.0,
            card_scroll_target: 0.0,
            card_scroll_from: 0.0,
            card_scroll_started: Instant::now(),
            card_scroll_anchor: usize::MAX,
            card_scroll_offsets: HashMap::new(),
            card_scroll_animations: HashMap::new(),
            active: false,
            dirty: false,
            drag: None,
            scrollbar_drag: None,
            notice: None,
            capture_rx: None,
            capture_wake: None,
            capture_gen: 0,
            capture_started: None,
            outgoing: Vec::new(),
            owned: None,
            next_id: 0,
            caret_base: Instant::now(),
            caret_visible: true,
            next_save: None,
            save_thread: None,
            drw: None,
            gpu_surface: None,
            gl_font: None,
            bloom: None,
            image_cache: HashMap::new(),
            gpu_texture_cache: HashMap::new(),
            text_texture_cache: HashMap::new(),
            text_layout_cache: HashMap::new(),
            gpu_panel_cache: HashMap::new(),
            surface_cache: HashMap::new(),
            card_metrics: None,
            hovered_card: None,
            hover_animations: HashMap::new(),
            selection_lifts: HashMap::new(),
            search_animations: Vec::new(),
            pointer_pos: None,
            layout_cache: OnceCell::new(),
        };
        let (cards, content_w) = clipboard.layout();
        assert_eq!(cards.len(), 4);
        assert_eq!(cards[0].x, CARD_EDGE);
        assert_eq!(cards[0].w, config::CLIPBOARD_TEXT_CARD_W);
        assert_eq!(Clipboard::card_h(), 84);
        assert!((cards[0].w * 9 - Clipboard::card_h() * 16).abs() <= 4);
        assert_eq!(
            cards[1].x - cards[0].x,
            config::CLIPBOARD_TEXT_CARD_W + CARD_GAP
        );
        assert_eq!(content_w, 4 * config::CLIPBOARD_TEXT_CARD_W + 3 * CARD_GAP);
        assert_eq!(
            Clipboard::card_clip_width(),
            config::CLIPBOARD_WIDTH - 2 * CARD_EDGE
        );
        // Three full cards stay visible.
        let span = config::CLIPBOARD_TEXT_CARD_W + CARD_GAP;
        let clip = Clipboard::card_clip_width();
        assert!(clip >= 3 * span - CARD_GAP);
        assert!(content_w > clip);
    }

    #[test]
    fn filtering_creates_incoming_and_outgoing_fade_animations() {
        let mut clipboard = clipboard_with_text_entries(&["one", "two", "three"]);
        clipboard.items[0].text = Some("one".to_string());
        clipboard.items[1].text = Some("two".to_string());
        clipboard.items[2].text = Some("three".to_string());
        clipboard.active = true;
        clipboard.rebuild_candidates();

        // Filtering to an entry that was already visible keeps its fully
        // opaque pose, while the entries that dropped out fade away.
        clipboard.query = "one".to_string();
        clipboard.cursor = clipboard.query.len();
        clipboard.query_changed();
        let retained: Vec<_> = clipboard
            .search_animations
            .iter()
            .filter(|animation| !animation.outgoing)
            .collect();
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].card.item, 0);
        assert_eq!(
            retained[0].from.alpha, 1.0,
            "a retained card must not restart from transparent"
        );
        let outgoing: Vec<_> = clipboard
            .search_animations
            .iter()
            .filter(|animation| animation.outgoing)
            .collect();
        assert_eq!(outgoing.len(), 2);
        for animation in outgoing {
            assert_eq!(animation.from.alpha, 1.0);
            assert_eq!(animation.to.alpha, 0.0);
        }

        // Once the strip is settled again, switching to a different entry
        // fades the new match in from transparent and the old one out.
        clipboard.search_animations.clear();
        clipboard.query = "two".to_string();
        clipboard.cursor = clipboard.query.len();
        clipboard.query_changed();
        let incoming = clipboard
            .search_animations
            .iter()
            .find(|animation| !animation.outgoing)
            .expect("the matching card must fade in");
        assert_eq!(incoming.from.alpha, 0.0);
        assert_eq!(incoming.to.alpha, 1.0);
        assert!(incoming.from.scale_x < 1.0);
        assert!(incoming.from.scale_y < 1.0);
        let leaving = clipboard
            .search_animations
            .iter()
            .find(|animation| animation.outgoing && animation.card.item == 0)
            .expect("the previous match must fade out");
        assert_eq!(leaving.from.alpha, 1.0);
        assert_eq!(leaving.to.alpha, 0.0);
        let solid = leaving.pose(leaving.started + Duration::from_millis(45));
        assert_eq!(
            solid.alpha, 1.0,
            "Finder holds row opacity until the delay, so an outgoing card must not wash out early"
        );
        let fading = leaving.pose(leaving.started + Duration::from_millis(115));
        assert!(
            fading.alpha > 0.0 && fading.alpha < 1.0,
            "outgoing cards fade after the delay"
        );
    }

    #[test]
    fn search_fade_animation_runs_on_the_frame_loop_until_it_settles() {
        let mut clipboard = clipboard_with_text_entries(&["one", "two"]);
        clipboard.items[0].text = Some("one".to_string());
        clipboard.items[1].text = Some("two".to_string());
        clipboard.rebuild_candidates();
        clipboard.query = "one".to_string();
        clipboard.cursor = clipboard.query.len();
        clipboard.query_changed();

        let started = clipboard
            .search_animations
            .iter()
            .map(|animation| animation.started)
            .min()
            .expect("filtering must leave an animation to run");

        // Mid-transition the fade is still in flight, so the tick must keep
        // the bar loop awake and repaint the strip.
        let midway = started + Duration::from_millis(115);
        assert!(clipboard.tick(midway));
        assert!(!clipboard.search_animations.is_empty());
        assert!(clipboard.search_animations.iter().any(|animation| {
            let alpha = animation.pose(midway).alpha;
            alpha > 0.0 && alpha < 1.0
        }));

        // Once the duration elapses the animation is dropped and the final
        // opaque frame is the one that stays on screen.
        clipboard.tick(started + SEARCH_ANIM);
        assert!(clipboard.search_animations.is_empty());
    }

    #[test]
    fn search_entries_animate_from_blurred_small_pose_to_full_pose() {
        let started = Instant::now();
        let animation = SearchAnimation {
            card: Card {
                item: 0,
                image: false,
                x: 0,
                w: config::CLIPBOARD_TEXT_CARD_W,
                image_h: 84,
            },
            from: SearchPose {
                x: 30.0,
                alpha: 0.0,
                scale_x: 0.9,
                scale_y: 0.7,
                blur: SEARCH_TEXT_BLUR,
            },
            to: SearchPose {
                x: 0.0,
                alpha: 1.0,
                scale_x: 1.0,
                scale_y: 1.0,
                blur: 0.0,
            },
            started,
            outgoing: false,
        };

        let initial = animation.pose(started);
        assert_eq!(initial.x, 30.0);
        assert_eq!(initial.alpha, 0.0);
        assert_eq!(initial.blur, SEARCH_TEXT_BLUR);

        let midway = animation.pose(started + Duration::from_millis(115));
        assert!(midway.alpha > 0.0 && midway.alpha < 1.0);
        assert!(midway.blur > 0.0 && midway.blur < SEARCH_TEXT_BLUR);

        // Finder delays the opacity ramp, so a new row is still invisible while
        // it starts moving and then fades in over the rest of the animation.
        let quarter = animation.pose(started + Duration::from_millis(45));
        assert_eq!(quarter.alpha, 0.0);
        let rising = animation.pose(started + Duration::from_millis(90));
        assert!(rising.alpha > 0.0 && rising.alpha < 0.5);

        let finished = animation.pose(started + SEARCH_ANIM);
        assert_eq!(finished.x, 0.0);
        assert_eq!(finished.alpha, 1.0);
        assert_eq!(finished.scale_x, 1.0);
        assert_eq!(finished.scale_y, 1.0);
        assert_eq!(finished.blur, 0.0);
    }

    #[test]
    fn text_and_image_cards_zoom_in_both_axes() {
        let card_h = Clipboard::card_h();
        let zoomed = (card_h as f32 * 0.7).round() as i32;

        assert_eq!(Clipboard::rendered_card_h(card_h, 0.7), zoomed);
        assert_eq!(Clipboard::rendered_card_h(card_h, 1.0), card_h);
        assert_eq!(
            Clipboard::rendered_card_h(card_h, 1.3),
            (card_h as f32 * 1.3).round() as i32
        );
    }

    #[test]
    fn drag_motion_requests_a_frame_without_an_animation() {
        let mut clipboard = clipboard_with_text_entries(&[
            "one", "two", "three", "four", "five", "six", "seven", "eight",
        ]);
        clipboard.drag = Some(Drag {
            x: 200,
            y: 0,
            offset: 0,
            moved: false,
        });

        // Outside the card row, so hover is idle and cannot mask the drag's
        // invalidation by starting an animation.
        clipboard.motion(120, 0, BUTTON1_MASK);
        assert!(clipboard.offset > 0);
        assert!(clipboard.dirty);

        assert!(clipboard.tick(Instant::now()));
        assert!(!clipboard.dirty);

        assert!(!clipboard.tick(Instant::now()));
    }

    #[test]
    fn motion_without_the_left_button_cancels_a_stale_drag() {
        let mut clipboard = clipboard_with_text_entries(&["one", "two"]);
        clipboard.drag = Some(Drag {
            x: 200,
            y: 0,
            offset: 0,
            moved: true,
        });
        clipboard.scroll_target = 40;

        // The release happened outside the popup and was not delivered; the
        // next motion still reports the button as up.
        clipboard.motion(120, 0, 0);
        assert!(clipboard.drag.is_none());
        assert_eq!(clipboard.offset, 0);
    }

    #[test]
    fn larger_text_padding_is_applied_inside_cards() {
        assert_eq!(TEXT_PAD, 12);
    }

    #[test]
    fn rounded_coverage_covers_center_and_clips_corner() {
        assert_eq!(rounded_coverage(50.0, 50.0, 100.0, 100.0, 16.0), 1.0);
        assert_eq!(rounded_coverage(0.0, 0.0, 100.0, 100.0, 16.0), 0.0);
    }

    #[test]
    fn image_hash_is_stable() {
        assert_eq!(
            Clipboard::hash_of(&[1, 2, 3]),
            Clipboard::hash_of(&[1, 2, 3])
        );
    }
}
