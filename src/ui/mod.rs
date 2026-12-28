//! Shared, backend-neutral UI models, layout, and hit regions.
#![allow(dead_code)]
//!
//! `draw_bar` is the common bar layout pipeline: inputs/measurements are
//! computed once here, and backend adapters consume the resulting section
//! rectangles and emit native windows/pixels. No X11 or Wayland calls live in
//! this module.

pub mod bar;

#[allow(unused_imports)]
pub use bar::{
    bar_widths, centered_bar_x, clock_bar_rect, place_bar, BarLayoutInput, BarPlacement,
    BarWidths,
};
