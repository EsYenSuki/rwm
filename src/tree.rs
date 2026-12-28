//! Compatibility layer: exposes the same public API as the original `tree.rs`.
//!
//! Backend-neutral core types live in `crate::core::tree` and
//! `crate::core::geometry`.  The original code used
//! `x11rb::protocol::xproto::Window` as the leaf type; we keep that name
//! around as an alias for `core::tree::LeafId` so call-sites do not change.
//!
//! Dwindle configuration constants (`DWINDLE_SPLIT_WIDTH_MULTIPLIER`,
//! `DWINDLE_DEFAULT_SPLIT_SHARE`) live in `crate::config` (single source of
//! truth, display-neutral), which is imported directly by callers.

pub use crate::core::tree::{append, LeafId, Node, resize_tiled, split_for_drop};

/// Original X11 `Window` type, for compatibility with older call-sites.
pub type Window = LeafId;

// Re-export geometry helpers that consumers of the old tree module may use.
pub use crate::core::geometry::{Edge, Gaps, Rect, ZONE_EDGES, corner_zone_rows, edge_zones, first_len, inset, resize_edges, resize_rect};
