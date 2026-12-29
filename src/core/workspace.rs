//! Backend-neutral workspace model: adoption, focus and tiled layout.
//!
//! Leaves are opaque `LeafId`s chosen by the caller, so this module never
//! sees a native window, surface or socket handle.  Wayland maps each
//! toplevel to a `LeafId`, and X11 can use the same model later.
//!
//! Two sets are kept apart:
//!
//! * *Adopted* leaves are focusable members.  Adoption gives a new leaf focus
//!   (adoption focus), and the stack orders them newest-focus-first.
//! * *Tiled* leaves are the subset that lives in the layout tree and gets a
//!   rectangle.  Tiling never changes focus, so a transient or floating leaf
//!   can be adopted without reshaping the layout.
//!
//! Focus fallback follows the X11 `stack_order` policy: unmapping the focused
//! member focuses the most recently used remaining member, not the last tree
//! leaf.

use std::collections::HashSet;

use crate::core::geometry::{Gaps, Rect};
use crate::core::policy::choose_focus;
use crate::core::tree::{append, LeafId, Node};

#[derive(Default)]
pub struct Workspace {
    tree: Option<Node>,
    /// Leaves with a layout rectangle.  Only these are passed to the tree.
    tiled: HashSet<LeafId>,
    /// Adopted leaves, tiled or not.
    members: HashSet<LeafId>,
    /// Adopted leaves in focus recency order, most recent first.
    stack: Vec<LeafId>,
    focus: Option<LeafId>,
}

impl Workspace {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adopts a new leaf and gives it focus.  Adopting a leaf that is already
    /// a member changes nothing, so a recommit cannot steal focus.
    pub fn adopt(&mut self, id: LeafId) -> bool {
        if !self.members.insert(id) {
            return false;
        }
        self.touch(id);
        self.focus = Some(id);
        true
    }

    /// Gives an adopted leaf a layout rectangle beside the tree.  Does not
    /// change focus.  Returns false for unknown or already tiled leaves.
    pub fn tile(&mut self, id: LeafId, area: Rect) -> bool {
        if !self.members.contains(&id) || !self.tiled.insert(id) {
            return false;
        }
        self.tree = Some(append(self.tree.take(), id, area));
        true
    }

    /// Removes a leaf's layout rectangle but keeps it adopted and focusable.
    pub fn untile(&mut self, id: LeafId) -> bool {
        if !self.tiled.remove(&id) {
            return false;
        }
        self.tree = self.tree.take().and_then(|tree| tree.remove(id));
        true
    }

    /// Adopts and tiles a leaf.  Mapping a leaf that is already tiled changes
    /// nothing, so a recommit cannot steal focus or reshape the layout.
    pub fn map(&mut self, id: LeafId, area: Rect) {
        self.adopt(id);
        self.tile(id, area);
    }

    /// Removes `id` entirely.  If it had focus, focus moves to the most
    /// recently focused remaining member.  Returns false for unknown ids.
    pub fn unmap(&mut self, id: LeafId) -> bool {
        if !self.members.remove(&id) {
            return false;
        }
        self.untile(id);
        self.stack.retain(|&member| member != id);
        if self.focus == Some(id) {
            self.focus = choose_focus(None, self.stack.iter().map(|&member| (member, true)));
        }
        true
    }

    /// Focuses a member.  Returns false when `id` is not in the workspace.
    pub fn focus(&mut self, id: LeafId) -> bool {
        if self.members.contains(&id) {
            self.touch(id);
            self.focus = Some(id);
            true
        } else {
            false
        }
    }

    /// Moves focus `delta` steps through the recency stack, wrapping around.
    /// The target becomes most recent, so repeated steps alternate between
    /// the two latest members, as Alt+Tab does.  Returns false when there is
    /// no other member to move to.
    pub fn focus_step(&mut self, delta: i32) -> bool {
        let len = self.stack.len();
        if len < 2 {
            return false;
        }
        let current = self
            .focus
            .and_then(|id| self.stack.iter().position(|&member| member == id))
            .unwrap_or(0);
        let next = if delta >= 0 {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        self.focus(self.stack[next])
    }

    pub fn focused(&self) -> Option<LeafId> {
        self.focus
    }

    /// Whether `id` is adopted (focusable), tiled or not.
    pub fn contains(&self, id: LeafId) -> bool {
        self.members.contains(&id)
    }

    /// Whether `id` has a layout rectangle.
    pub fn is_tiled(&self, id: LeafId) -> bool {
        self.tiled.contains(&id)
    }

    /// Number of adopted leaves.
    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    /// Computes every tiled leaf's rectangle inside `area`, in tree order.
    pub fn layout(&self, area: Rect, gaps: &Gaps) -> Vec<(LeafId, Rect)> {
        let mut out = Vec::with_capacity(self.tiled.len());
        if let Some(tree) = &self.tree {
            tree.layout(area, &self.tiled, gaps, &mut out);
        }
        out
    }

    fn touch(&mut self, id: LeafId) {
        self.stack.retain(|&member| member != id);
        self.stack.insert(0, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
    };

    fn no_gaps() -> Gaps {
        Gaps::default()
    }

    #[test]
    fn first_map_takes_whole_area_and_focus() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        assert_eq!(ws.focused(), Some(1));
        assert_eq!(ws.layout(AREA, &no_gaps()), vec![(1, AREA)]);
    }

    #[test]
    fn second_map_splits_area_and_takes_focus() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        ws.map(2, AREA);
        assert_eq!(ws.focused(), Some(2));
        let layout = ws.layout(AREA, &no_gaps());
        assert_eq!(layout.len(), 2);
        let total: u64 = layout
            .iter()
            .map(|(_, r)| u64::from(r.w) * u64::from(r.h))
            .sum();
        assert_eq!(total, u64::from(AREA.w) * u64::from(AREA.h));
        assert!(layout.iter().all(|(_, r)| r.w > 0 && r.h > 0));
    }

    #[test]
    fn remapping_existing_member_does_not_steal_focus() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        ws.map(2, AREA);
        ws.map(1, AREA);
        ws.map(1, AREA);
        assert_eq!(ws.len(), 2);
        assert_eq!(ws.focused(), Some(2));
        assert_eq!(ws.layout(AREA, &no_gaps()).len(), 2);
    }

    #[test]
    fn unmap_fallback_follows_stack_not_tree_order() {
        let mut ws = Workspace::new();
        for id in 1..=4 {
            ws.map(id, AREA);
        }
        assert!(ws.focus(1));
        assert!(ws.unmap(1));
        // Stack is [1, 4, 3, 2]; tree-first would pick 2.
        assert_eq!(ws.focused(), Some(4));
    }

    #[test]
    fn unmapping_unfocused_member_keeps_focus() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        ws.map(2, AREA);
        assert!(ws.unmap(1));
        assert_eq!(ws.focused(), Some(2));
    }

    #[test]
    fn unmapping_focused_member_falls_back_to_remaining() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        ws.map(2, AREA);
        assert!(ws.unmap(2));
        assert_eq!(ws.focused(), Some(1));
        assert_eq!(ws.layout(AREA, &no_gaps()), vec![(1, AREA)]);
    }

    #[test]
    fn unmapping_last_member_clears_focus() {
        let mut ws = Workspace::new();
        ws.map(7, AREA);
        assert!(ws.unmap(7));
        assert!(ws.is_empty());
        assert_eq!(ws.focused(), None);
        assert!(ws.layout(AREA, &no_gaps()).is_empty());
    }

    #[test]
    fn unknown_ids_are_rejected() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        assert!(!ws.focus(9));
        assert!(!ws.unmap(9));
        assert!(!ws.tile(9, AREA));
        assert!(!ws.untile(9));
        assert_eq!(ws.focused(), Some(1));
    }

    #[test]
    fn focus_moves_between_members() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        ws.map(2, AREA);
        assert!(ws.focus(1));
        assert_eq!(ws.focused(), Some(1));
        assert!(ws.contains(2));
    }

    #[test]
    fn unmap_falls_back_to_most_recently_focused_not_last_leaf() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        ws.map(2, AREA);
        ws.map(3, AREA);
        assert!(ws.focus(1));
        assert!(ws.unmap(1));
        assert_eq!(ws.focused(), Some(3));
        assert!(ws.focus(2));
        ws.map(4, AREA);
        assert!(ws.unmap(4));
        assert_eq!(ws.focused(), Some(2));
    }

    #[test]
    fn adopted_untiled_leaf_takes_focus_but_no_geometry() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        assert!(ws.adopt(2));
        assert_eq!(ws.focused(), Some(2));
        assert!(ws.contains(2));
        assert!(!ws.is_tiled(2));
        assert_eq!(ws.layout(AREA, &no_gaps()), vec![(1, AREA)]);
    }

    #[test]
    fn tiling_an_adopted_leaf_keeps_its_focus() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        ws.adopt(2);
        assert!(ws.tile(2, AREA));
        assert_eq!(ws.focused(), Some(2));
        assert!(ws.is_tiled(2));
        assert_eq!(ws.layout(AREA, &no_gaps()).len(), 2);
        assert!(!ws.tile(2, AREA));
    }

    #[test]
    fn untile_keeps_membership_and_focus() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        ws.map(2, AREA);
        assert!(ws.untile(2));
        assert!(ws.contains(2));
        assert_eq!(ws.focused(), Some(2));
        assert_eq!(ws.layout(AREA, &no_gaps()), vec![(1, AREA)]);
        assert!(!ws.untile(2));
    }

    #[test]
    fn tile_requires_adoption() {
        let mut ws = Workspace::new();
        assert!(!ws.tile(5, AREA));
        assert!(!ws.contains(5));
    }

    #[test]
    fn unmapping_untiled_focused_leaf_falls_back_to_tiled_member() {
        let mut ws = Workspace::new();
        ws.map(1, AREA);
        ws.adopt(2);
        assert!(ws.unmap(2));
        assert_eq!(ws.focused(), Some(1));
        assert_eq!(ws.layout(AREA, &no_gaps()), vec![(1, AREA)]);
    }
}
