//! Compatibility layer: the original `keys.rs` with all X11 bindings.
//!
//! Pure action / keymap types live in `crate::core::actions`.  This module
//! re-exports them and adds X11 keysym constants so existing call-sites do
//! not change.

pub use crate::core::actions::{
    Action, Direction, GapScope, Key as KeyDef, MOD_4, MOD_SHIFT,
    TAG_COUNT, TAGMASK, bindings,
};

// X11 keysym constants.  These are the same numeric values that the C
// header provides; they let us build the bindings table with the real
// keysym values rather than the pure-constants from core::actions.
pub use x11::keysym::*;

/// A single keybinding using X11's `keysym::Keysym` (u32).
pub type Key = KeyDef;
