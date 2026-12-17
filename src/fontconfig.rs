//! Single set of Fontconfig FFI declarations shared by the finder, GL text,
//! Xft text and notification code. Declaring each symbol once avoids
//! mismatched redundant `extern` blocks across modules.

use std::ffi::{c_char, c_double, c_int, c_uint, c_void};

pub use x11::xft::{FcCharSet, FcPattern};

pub type FcBool = c_int;
pub type FcResult = c_int;

pub const FC_TRUE: FcBool = 1;
/// `FcMatchPattern` from fontconfig.h.
pub const FC_MATCH_PATTERN: c_int = 0;
/// `FcResultMatch` from fontconfig.h.
pub const FC_RESULT_MATCH: c_int = 0;

#[link(name = "fontconfig")]
unsafe extern "C" {
    pub fn FcNameParse(name: *const c_char) -> *mut FcPattern;
    pub fn FcNameUnparse(pattern: *mut FcPattern) -> *mut c_char;
    pub fn FcStrFree(name: *mut c_char);
    pub fn FcPatternCreate() -> *mut FcPattern;
    pub fn FcPatternDuplicate(p: *const FcPattern) -> *mut FcPattern;
    pub fn FcPatternDel(pattern: *mut FcPattern, object: *const c_char) -> c_int;
    pub fn FcPatternAddDouble(
        pattern: *mut FcPattern,
        object: *const c_char,
        value: c_double,
    ) -> c_int;
    #[cfg(test)]
    pub fn FcPatternAddInteger(
        pattern: *mut FcPattern,
        object: *const c_char,
        value: c_int,
    ) -> FcBool;
    pub fn FcPatternAddCharSet(
        pattern: *mut FcPattern,
        object: *const c_char,
        cs: *const FcCharSet,
    ) -> FcBool;
    pub fn FcPatternAddBool(
        pattern: *mut FcPattern,
        object: *const c_char,
        value: FcBool,
    ) -> FcBool;
    pub fn FcPatternGetString(
        pattern: *const FcPattern,
        object: *const c_char,
        n: c_int,
        value: *mut *mut c_char,
    ) -> FcResult;
    pub fn FcPatternGetInteger(
        pattern: *const FcPattern,
        object: *const c_char,
        n: c_int,
        value: *mut c_int,
    ) -> FcResult;
    pub fn FcPatternGetDouble(
        pattern: *const FcPattern,
        object: *const c_char,
        n: c_int,
        value: *mut c_double,
    ) -> c_int;
    pub fn FcPatternGetBool(
        pattern: *const FcPattern,
        object: *const c_char,
        n: c_int,
        value: *mut FcBool,
    ) -> FcBool;
    pub fn FcConfigSubstitute(
        config: *mut c_void,
        p: *mut FcPattern,
        kind: c_int,
    ) -> FcBool;
    pub fn FcDefaultSubstitute(p: *mut FcPattern);
    pub fn FcFontMatch(
        config: *mut c_void,
        p: *mut FcPattern,
        result: *mut FcResult,
    ) -> *mut FcPattern;
    pub fn FcCharSetCreate() -> *mut FcCharSet;
    pub fn FcCharSetDestroy(cs: *mut FcCharSet);
    pub fn FcCharSetAddChar(cs: *mut FcCharSet, cp: c_uint) -> FcBool;
    pub fn FcPatternDestroy(p: *mut FcPattern);
}
