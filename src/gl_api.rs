//! Runtime dispatch for the OpenGL subset used by rwm's renderers.
//!
//! Every drawing call goes through this module. When `--vulkan` selected a
//! live [`crate::vk::VkSurface`], calls are translated to Vulkan commands in
//! [`crate::vk_render`]; otherwise they call the existing OpenGL/EGL symbols.
//! Same source code, two backends.

#![allow(non_snake_case, dead_code)]

use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};

pub use ::gl::types;
pub use ::gl::{
    BGRA, BLEND, CLAMP_TO_EDGE, COLOR_ATTACHMENT0, COLOR_BUFFER_BIT, COMPILE_STATUS, DEPTH_TEST,
    FRAGMENT_SHADER, FRAMEBUFFER, FRAMEBUFFER_COMPLETE, LINEAR, LINK_STATUS, NEAREST, NO_ERROR, ONE,
    ONE_MINUS_SRC_ALPHA, QUADS, RGBA, SCISSOR_BOX, SCISSOR_TEST, SRC_ALPHA, TEXTURE0, TEXTURE_2D,
    TEXTURE_MAG_FILTER, TEXTURE_MIN_FILTER, TEXTURE_WRAP_S, TEXTURE_WRAP_T, UNPACK_ALIGNMENT,
    UNSIGNED_BYTE, VERTEX_SHADER,
};
use gl::types::{GLboolean, GLchar, GLdouble, GLenum, GLfloat, GLint, GLsizei, GLuint};

static VULKAN_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Tests in `gl`, `vk`, and `vk_render` mutate process-global display/GPU
/// state (`VULKAN_ACTIVE`, the Vulkan renderer singleton, and the GL loader).
/// They must serialize across modules, not just within each module.
#[cfg(test)]
pub(crate) static GPU_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn set_vulkan_active(active: bool) {
    VULKAN_ACTIVE.store(active, Ordering::SeqCst);
}

pub(crate) fn vulkan() -> bool {
    VULKAN_ACTIVE.load(Ordering::SeqCst)
}

/// Resolve all GL symbols through EGL for the OpenGL backend.
pub fn load_with<F>(loadfn: F)
where
    F: FnMut(&'static str) -> *const c_void,
{
    ::gl::load_with(loadfn)
}

macro_rules! loaded_module {
    ($($name:ident),+ $(,)?) => {
        $(
            #[allow(non_snake_case)]
            pub mod $name {
                pub fn is_loaded() -> bool {
                    crate::gl_api::vulkan() || ::gl::$name::is_loaded()
                }
            }
        )+
    };
}

loaded_module!(
    GenFramebuffers,
    BindFramebuffer,
    FramebufferTexture2D,
    CheckFramebufferStatus,
    DeleteFramebuffers,
    CreateShader,
    ShaderSource,
    CompileShader,
    GetShaderiv,
    CreateProgram,
    AttachShader,
    LinkProgram,
    GetProgramiv,
    UseProgram,
    GetUniformLocation,
    Uniform1i,
    Uniform2f,
    DeleteShader,
    DeleteProgram,
    GenTextures,
    DeleteTextures,
    BindTexture,
    TexImage2D,
    TexParameteri,
    Viewport,
    ClearColor,
    Clear,
    Enable,
    Disable,
    IsEnabled,
    ActiveTexture,
    BlendFunc,
    BlendFuncSeparate,
    GetShaderInfoLog,
    GetProgramInfoLog,
);

/// Compatibility fixed-function entry points, dispatched to Vulkan or GL.
pub struct CompatGl;

static COMPAT: CompatGl = CompatGl;

pub fn compat() -> Result<&'static CompatGl, &'static str> {
    Ok(&COMPAT)
}

impl CompatGl {
    pub fn begin(&self, mode: GLenum) {
        if vulkan() {
            crate::vk_render::compat_begin(mode);
        } else {
            crate::gl::compat().unwrap().begin(mode);
        }
    }
    pub fn end(&self) {
        if vulkan() {
            crate::vk_render::compat_end();
        } else {
            crate::gl::compat().unwrap().end();
        }
    }
    pub fn color4f(&self, r: GLfloat, g: GLfloat, b: GLfloat, a: GLfloat) {
        if vulkan() {
            crate::vk_render::compat_color4f(r, g, b, a);
        } else {
            crate::gl::compat().unwrap().color4f(r, g, b, a);
        }
    }
    pub fn load_identity(&self) {
        if vulkan() {
            crate::vk_render::compat_load_identity();
        } else {
            crate::gl::compat().unwrap().load_identity();
        }
    }
    pub fn matrix_mode(&self, mode: GLenum) {
        if vulkan() {
            crate::vk_render::compat_matrix_mode(mode);
        } else {
            crate::gl::compat().unwrap().matrix_mode(mode);
        }
    }
    pub fn ortho(
        &self,
        left: GLdouble,
        right: GLdouble,
        bottom: GLdouble,
        top: GLdouble,
        near: GLdouble,
        far: GLdouble,
    ) {
        if vulkan() {
            crate::vk_render::compat_ortho(left, right, bottom, top, near, far);
        } else {
            crate::gl::compat().unwrap().ortho(left, right, bottom, top, near, far);
        }
    }
    pub fn pop_matrix(&self) {
        if vulkan() {
            crate::vk_render::compat_pop_matrix();
        } else {
            crate::gl::compat().unwrap().pop_matrix();
        }
    }
    pub fn push_matrix(&self) {
        if vulkan() {
            crate::vk_render::compat_push_matrix();
        } else {
            crate::gl::compat().unwrap().push_matrix();
        }
    }
    pub fn scalef(&self, x: GLfloat, y: GLfloat, z: GLfloat) {
        if vulkan() {
            crate::vk_render::compat_scalef(x, y, z);
        } else {
            crate::gl::compat().unwrap().scalef(x, y, z);
        }
    }
    pub fn tex_coord2f(&self, s: GLfloat, t: GLfloat) {
        if vulkan() {
            crate::vk_render::compat_tex_coord2f(s, t);
        } else {
            crate::gl::compat().unwrap().tex_coord2f(s, t);
        }
    }
    pub fn tex_envf(&self, target: GLenum, pname: GLenum, param: GLfloat) {
        if vulkan() {
            crate::vk_render::compat_tex_envf(target, pname, param);
        } else {
            crate::gl::compat().unwrap().tex_envf(target, pname, param);
        }
    }
    pub fn tex_envi(&self, target: GLenum, pname: GLenum, param: GLint) {
        if vulkan() {
            crate::vk_render::compat_tex_envi(target, pname, param);
        } else {
            crate::gl::compat().unwrap().tex_envi(target, pname, param);
        }
    }
    pub fn translatef(&self, x: GLfloat, y: GLfloat, z: GLfloat) {
        if vulkan() {
            crate::vk_render::compat_translatef(x, y, z);
        } else {
            crate::gl::compat().unwrap().translatef(x, y, z);
        }
    }
    pub fn vertex2f(&self, x: GLfloat, y: GLfloat) {
        if vulkan() {
            crate::vk_render::compat_vertex2f(x, y);
        } else {
            crate::gl::compat().unwrap().vertex2f(x, y);
        }
    }
}

pub unsafe fn Viewport(x: GLint, y: GLint, width: GLsizei, height: GLsizei) {
    if vulkan() {
        crate::vk_render::viewport(x, y, width, height);
    } else {
        unsafe { ::gl::Viewport(x, y, width, height) }
    }
}

pub unsafe fn ClearColor(red: GLfloat, green: GLfloat, blue: GLfloat, alpha: GLfloat) {
    if vulkan() {
        crate::vk_render::clear_color(red, green, blue, alpha);
    } else {
        unsafe { ::gl::ClearColor(red, green, blue, alpha) }
    }
}

pub unsafe fn Clear(mask: GLenum) {
    if vulkan() {
        crate::vk_render::clear(mask);
    } else {
        unsafe { ::gl::Clear(mask) }
    }
}

pub unsafe fn Enable(cap: GLenum) {
    if vulkan() {
        crate::vk_render::enable(cap);
    } else {
        unsafe { ::gl::Enable(cap) }
    }
}

pub unsafe fn Disable(cap: GLenum) {
    if vulkan() {
        crate::vk_render::disable(cap);
    } else {
        unsafe { ::gl::Disable(cap) }
    }
}

pub unsafe fn IsEnabled(cap: GLenum) -> GLboolean {
    if vulkan() {
        crate::vk_render::is_enabled(cap)
    } else {
        unsafe { ::gl::IsEnabled(cap) }
    }
}

pub unsafe fn Scissor(x: GLint, y: GLint, width: GLsizei, height: GLsizei) {
    if vulkan() {
        crate::vk_render::scissor(x, y, width, height);
    } else {
        unsafe { ::gl::Scissor(x, y, width, height) }
    }
}

pub unsafe fn GetIntegerv(pname: GLenum, data: *mut GLint) {
    if vulkan() {
        crate::vk_render::get_integerv(pname, data);
    } else {
        unsafe { ::gl::GetIntegerv(pname, data) }
    }
}

pub unsafe fn BlendFunc(sfactor: GLenum, dfactor: GLenum) {
    if vulkan() {
        crate::vk_render::blend_func(sfactor, dfactor);
    } else {
        unsafe { ::gl::BlendFunc(sfactor, dfactor) }
    }
}

pub unsafe fn BlendFuncSeparate(
    srcRGB: GLenum,
    dstRGB: GLenum,
    srcAlpha: GLenum,
    dstAlpha: GLenum,
) {
    if vulkan() {
        crate::vk_render::blend_func_separate(srcRGB, dstRGB, srcAlpha, dstAlpha);
    } else {
        unsafe { ::gl::BlendFuncSeparate(srcRGB, dstRGB, srcAlpha, dstAlpha) }
    }
}

pub unsafe fn ActiveTexture(texture: GLenum) {
    if vulkan() {
        crate::vk_render::active_texture(texture);
    } else {
        unsafe { ::gl::ActiveTexture(texture) }
    }
}

pub unsafe fn PixelStorei(pname: GLenum, param: GLint) {
    if vulkan() {
        crate::vk_render::pixel_storei(pname, param);
    } else {
        unsafe { ::gl::PixelStorei(pname, param) }
    }
}

pub unsafe fn GenTextures(n: GLsizei, textures: *mut GLuint) {
    if vulkan() {
        crate::vk_render::gen_textures(n, textures);
    } else {
        unsafe { ::gl::GenTextures(n, textures) }
    }
}

pub unsafe fn DeleteTextures(n: GLsizei, textures: *const GLuint) {
    if vulkan() {
        crate::vk_render::delete_textures(n, textures);
    } else {
        unsafe { ::gl::DeleteTextures(n, textures) }
    }
}

pub unsafe fn BindTexture(target: GLenum, texture: GLuint) {
    if vulkan() {
        crate::vk_render::bind_texture(target, texture);
    } else {
        unsafe { ::gl::BindTexture(target, texture) }
    }
}

pub unsafe fn TexParameteri(target: GLenum, pname: GLenum, param: GLint) {
    if vulkan() {
        crate::vk_render::tex_parameteri(target, pname, param);
    } else {
        unsafe { ::gl::TexParameteri(target, pname, param) }
    }
}

pub unsafe fn TexImage2D(
    target: GLenum,
    level: GLint,
    internalformat: GLint,
    width: GLsizei,
    height: GLsizei,
    border: GLint,
    format: GLenum,
    type_: GLenum,
    pixels: *const c_void,
) {
    if vulkan() {
        crate::vk_render::tex_image2d(
            target, level, internalformat, width, height, border, format, type_, pixels,
        );
    } else {
        unsafe {
            ::gl::TexImage2D(
                target, level, internalformat, width, height, border, format, type_, pixels,
            )
        }
    }
}

pub unsafe fn GenFramebuffers(n: GLsizei, framebuffers: *mut GLuint) {
    if vulkan() {
        crate::vk_render::gen_framebuffers(n, framebuffers);
    } else {
        unsafe { ::gl::GenFramebuffers(n, framebuffers) }
    }
}

pub unsafe fn DeleteFramebuffers(n: GLsizei, framebuffers: *const GLuint) {
    if vulkan() {
        crate::vk_render::delete_framebuffers(n, framebuffers);
    } else {
        unsafe { ::gl::DeleteFramebuffers(n, framebuffers) }
    }
}

pub unsafe fn BindFramebuffer(target: GLenum, framebuffer: GLuint) {
    if vulkan() {
        crate::vk_render::bind_framebuffer(target, framebuffer);
    } else {
        unsafe { ::gl::BindFramebuffer(target, framebuffer) }
    }
}

pub unsafe fn FramebufferTexture2D(
    target: GLenum,
    attachment: GLenum,
    textarget: GLenum,
    texture: GLuint,
    level: GLint,
) {
    if vulkan() {
        crate::vk_render::framebuffer_texture2d(
            target, attachment, textarget, texture, level,
        );
    } else {
        unsafe {
            ::gl::FramebufferTexture2D(target, attachment, textarget, texture, level)
        }
    }
}

pub unsafe fn CheckFramebufferStatus(target: GLenum) -> GLenum {
    if vulkan() {
        crate::vk_render::check_framebuffer_status(target)
    } else {
        unsafe { ::gl::CheckFramebufferStatus(target) }
    }
}

pub unsafe fn GetError() -> GLenum {
    if vulkan() {
        crate::vk_render::get_error()
    } else {
        unsafe { ::gl::GetError() }
    }
}

pub unsafe fn Finish() {
    if vulkan() {
        crate::vk_render::finish();
    } else {
        unsafe { ::gl::Finish() }
    }
}

pub unsafe fn CreateShader(kind: GLenum) -> GLuint {
    if vulkan() {
        crate::vk_render::create_shader(kind)
    } else {
        unsafe { ::gl::CreateShader(kind) }
    }
}

pub unsafe fn ShaderSource(
    shader: GLuint,
    count: GLsizei,
    string: *const *const GLchar,
    length: *const GLint,
) {
    if vulkan() {
        crate::vk_render::shader_source(shader, count, string, length);
    } else {
        unsafe { ::gl::ShaderSource(shader, count, string, length) }
    }
}

pub unsafe fn CompileShader(shader: GLuint) {
    if vulkan() {
        crate::vk_render::compile_shader(shader);
    } else {
        unsafe { ::gl::CompileShader(shader) }
    }
}

pub unsafe fn GetShaderiv(shader: GLuint, pname: GLenum, params: *mut GLint) {
    if vulkan() {
        crate::vk_render::get_shaderiv(shader, pname, params);
    } else {
        unsafe { ::gl::GetShaderiv(shader, pname, params) }
    }
}

pub unsafe fn GetShaderInfoLog(
    shader: GLuint,
    maxLength: GLsizei,
    length: *mut GLsizei,
    infoLog: *mut GLchar,
) {
    if vulkan() {
        crate::vk_render::get_shader_info_log(shader, maxLength, length, infoLog);
    } else {
        unsafe { ::gl::GetShaderInfoLog(shader, maxLength, length, infoLog) }
    }
}

pub unsafe fn DeleteShader(shader: GLuint) {
    if vulkan() {
        crate::vk_render::delete_shader(shader);
    } else {
        unsafe { ::gl::DeleteShader(shader) }
    }
}

pub unsafe fn CreateProgram() -> GLuint {
    if vulkan() {
        crate::vk_render::create_program()
    } else {
        unsafe { ::gl::CreateProgram() }
    }
}

pub unsafe fn AttachShader(program: GLuint, shader: GLuint) {
    if vulkan() {
        crate::vk_render::attach_shader(program, shader);
    } else {
        unsafe { ::gl::AttachShader(program, shader) }
    }
}

pub unsafe fn LinkProgram(program: GLuint) {
    if vulkan() {
        crate::vk_render::link_program(program);
    } else {
        unsafe { ::gl::LinkProgram(program) }
    }
}

pub unsafe fn GetProgramiv(program: GLuint, pname: GLenum, params: *mut GLint) {
    if vulkan() {
        crate::vk_render::get_programiv(program, pname, params);
    } else {
        unsafe { ::gl::GetProgramiv(program, pname, params) }
    }
}

pub unsafe fn GetProgramInfoLog(
    program: GLuint,
    maxLength: GLsizei,
    length: *mut GLsizei,
    infoLog: *mut GLchar,
) {
    if vulkan() {
        crate::vk_render::get_program_info_log(program, maxLength, length, infoLog);
    } else {
        unsafe { ::gl::GetProgramInfoLog(program, maxLength, length, infoLog) }
    }
}

pub unsafe fn DeleteProgram(program: GLuint) {
    if vulkan() {
        crate::vk_render::delete_program(program);
    } else {
        unsafe { ::gl::DeleteProgram(program) }
    }
}

pub unsafe fn GetUniformLocation(program: GLuint, name: *const GLchar) -> GLint {
    if vulkan() {
        crate::vk_render::get_uniform_location(program, name)
    } else {
        unsafe { ::gl::GetUniformLocation(program, name) }
    }
}

pub unsafe fn UseProgram(program: GLuint) {
    if vulkan() {
        crate::vk_render::use_program(program);
    } else {
        unsafe { ::gl::UseProgram(program) }
    }
}

pub unsafe fn Uniform1i(location: GLint, v0: GLint) {
    if vulkan() {
        crate::vk_render::uniform1i(location, v0);
    } else {
        unsafe { ::gl::Uniform1i(location, v0) }
    }
}

pub unsafe fn Uniform2f(location: GLint, v0: GLfloat, v1: GLfloat) {
    if vulkan() {
        crate::vk_render::uniform2f(location, v0, v1);
    } else {
        unsafe { ::gl::Uniform2f(location, v0, v1) }
    }
}

/// Only used by the EGL readback fallback (never reachable on Vulkan).
pub unsafe fn ReadPixels(
    x: GLint,
    y: GLint,
    width: GLsizei,
    height: GLsizei,
    format: GLenum,
    type_: GLenum,
    pixels: *mut c_void,
) {
    unsafe { ::gl::ReadPixels(x, y, width, height, format, type_, pixels) }
}

// Explicit re-exports of GL types/functions used with absolute paths (`::gl::`).
pub const GL_SCISSOR_TEST: GLenum = 0x0C11;
pub type GLsizeiAlias = GLsizei;
#[allow(unused_imports)]
use c_char as _UnusedCChar;
