pub mod geometry;
pub mod tree;
pub mod actions;
pub mod rules;

// Re-export all public items from submodules for convenient access via `core::*`.
pub use self::geometry::{Edge, Gaps, Rect, ZONE_EDGES, corner_zone_rows, edge_zones, first_len, inset, resize_edges, resize_rect};
pub use self::tree::{append, LeafId, Node, resize_tiled, split_for_drop};
pub use self::actions::{Action, Direction, GapScope, Key as KeyDef, MOD_1, MOD_4, MOD_CONTROL, MOD_SHIFT, TAG_COUNT, TAGMASK, bindings};
pub use self::rules::{AnimationSelection, Condition, EffectOptions, Metadata, Rule, apply_rules, collect_matching_animations};
