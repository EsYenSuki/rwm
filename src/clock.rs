//! OpenGL text rendering for the separate `dwm-clock-ex` window.
//!
//! The clock text is only a handful of glyphs, so the expensive parts are the
//! font setup and XRender presentation, not the five quads themselves.
//! `GlFont` already keeps one uploaded texture per glyph and caches HarfBuzz
//! shaping, which gives the per-frame animation the same glyph reuse as the
//! clipboard cards. Only the characters whose value changed are animated; the
//! rest of the string is drawn once per frame at its fixed position.

use std::error::Error;

use x11::xlib;

use crate::bar::{BORDERPX, CLOCKPAD, Metrics, VERTPADBAR, scheme_norm, scheme_title};
use crate::config;
use crate::drw::Drw;
use crate::finder::Finder;
use crate::gl::{CompatGl, EglSurface, GlFont, compat as gl_compat};
use crate::text::FONTS;

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

const GL_PROJECTION: u32 = 0x1701;
const GL_MODELVIEW: u32 = 0x1700;

/// Owns the EGL surface and its glyph cache. Field order is drop order: glyph
/// textures must be deleted while the context is current, before the surface
/// releases that context.
pub struct ClockGl {
    font: GlFont,
    surface: EglSurface,
}

impl Drop for ClockGl {
    fn drop(&mut self) {
        // Another GL popup may have made its own context current. Rebind this
        // one so dropping `font` deletes its textures from the right context.
        let _ = self.surface.make_current();
    }
}

impl ClockGl {
    pub fn new(dpy: *mut xlib::Display, screen: i32, visual: *mut xlib::Visual) -> Result<ClockGl> {
        let surface = EglSurface::new(dpy, visual, 1, 1, config::EGL_FALLBACK != 0)?;
        // The surface constructor leaves its context current, which is
        // required before FreeType glyph textures can be uploaded.
        let font = Finder::gl_font_for_names(dpy, screen, &FONTS)?;
        Ok(ClockGl { font, surface })
    }

    /// Draw the clock into the transparent ARGB window. `progress` is `None`
    /// for a static frame; otherwise the old text slides up while the new one
    /// enters from below, with both clipped to the clock's text band.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        drw: &Drw,
        win: xlib::Window,
        visual: *mut xlib::Visual,
        width: u32,
        height: u32,
        metrics: &Metrics,
        old: &str,
        new: &str,
        progress: Option<f32>,
        focused: bool,
    ) -> Result {
        // The same EGL surface is reused for every monitor's clock window.
        // EGL writes it outside the Xlib request stream, so wait for the
        // previous `map_picture` composite to finish reading it before
        // clearing (or resizing) it for the next window. Without this, both
        // monitors could show whichever text was drawn last.
        drw.sync();

        let width = width.max(1);
        let height = height.max(1);
        if self.surface.size() != (width, height) {
            self.surface.resize(width, height)?;
        }
        self.surface.make_current()?;

        let c = gl_compat()?;
        unsafe {
            gl::Viewport(0, 0, width as i32, height as i32);
            gl::Disable(gl::DEPTH_TEST);
            gl::Disable(gl::SCISSOR_TEST);
            gl::ClearColor(0.0, 0.0, 0.0, 0.0);
            gl::Clear(gl::COLOR_BUFFER_BIT);
        }
        // Same top-left origin convention as the Finder and clipboard text.
        c.matrix_mode(GL_PROJECTION);
        c.load_identity();
        c.ortho(0.0, width as f64, height as f64, 0.0, -1.0, 1.0);
        c.matrix_mode(GL_MODELVIEW);
        c.load_identity();

        let scheme = if focused {
            scheme_title()
        } else {
            scheme_norm()
        };
        let fg = scheme.fg;
        let color = (fg[0], fg[1], fg[2]);
        let alpha = fg[3].clamp(0.0, 1.0);

        let tcw = metrics.text_width(new) + 2 * CLOCKPAD;
        let text_x = ((width as i32 - tcw) / 2).max(0) + CLOCKPAD;
        let ty = BORDERPX + VERTPADBAR / 2;
        let th = (height as i32 - VERTPADBAR).max(1);
        let baseline = ty + (th - self.font.height) / 2 + self.font.ascender();
        let travel = th as f32;
        let p = progress.map(|p| p.clamp(0.0, 1.0));

        let mut prefix = 0i32;
        for (byte, ch) in new.char_indices() {
            let len = ch.len_utf8();
            let next = &new[byte..byte + len];
            let cell_x = text_x + prefix;
            let cell_w = metrics.text_width(next).max(1);
            prefix += cell_w;

            // Clip each glyph to its own cell so the outgoing and incoming
            // digits cannot overlap the neighbouring character.
            let clip_x = (cell_x - 1).max(0);
            let clip_w = (cell_w + 2).max(1);
            unsafe {
                gl::Enable(gl::SCISSOR_TEST);
                gl::Scissor(clip_x, height as i32 - ty - th, clip_w, th);
            }

            let old_glyph = old
                .get(byte..byte + len)
                .filter(|old| *old != next && old.chars().count() == 1);
            if let (Some(p), Some(old_glyph)) = (p, old_glyph) {
                draw_glyph(
                    c,
                    &self.font,
                    old_glyph,
                    cell_x,
                    baseline - (p * travel) as i32,
                    color,
                    alpha * (1.0 - p),
                )?;
                draw_glyph(
                    c,
                    &self.font,
                    next,
                    cell_x,
                    baseline + ((1.0 - p) * travel) as i32,
                    color,
                    alpha * p,
                )?;
            } else {
                draw_glyph(c, &self.font, next, cell_x, baseline, color, alpha)?;
            }
        }
        unsafe {
            gl::Disable(gl::SCISSOR_TEST);
        }

        self.surface.finish()?;
        drw.map_picture(self.surface.picture(), win, visual, 0, 0, width, height, 0);
        Ok(())
    }
}

fn draw_glyph(
    c: &CompatGl,
    font: &GlFont,
    text: &str,
    x: i32,
    baseline: i32,
    color: (f32, f32, f32),
    alpha: f32,
) -> Result {
    if alpha <= 0.001 {
        return Ok(());
    }
    c.push_matrix();
    c.load_identity();
    font.draw_text(text, x, baseline, u32::MAX, color, alpha)?;
    c.pop_matrix();
    Ok(())
}
