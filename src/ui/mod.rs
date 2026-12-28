//! Shared, backend-neutral UI models, layout, and hit regions.
#![allow(dead_code)]
//!
//! `draw_bar` is the common bar layout pipeline: inputs/measurements are
//! computed once here, and backend adapters consume the resulting section
//! rectangles and emit native windows/pixels. No X11 or Wayland calls live in
//! this module.

pub mod bar;
pub mod status;
pub mod osd;
pub mod shape;

#[allow(unused_imports)]
pub use bar::{
    bar_widths, centered_bar_x, clock_bar_commands, clock_bar_rect, clock_text_width, kb_commands,
    mpris_transport_hit, place_bar, tag_at, tags_commands, tags_width, title_commands, BarIcon,
    BarLayoutInput, BarPlacement, BarWidths, BarWidthsInput,
};
