/// Window management policy decisions extracted from `wm.rs`.
///
/// Each function is pure: it takes only stateless inputs (booleans,
/// opaque window IDs, config constants, shared geometry) and returns a
/// policy result. No X11, Wayland, or platform-specific types are used.
///
/// These are the G3 policy seams: the same decision logic is reused by
/// both the X11 adapter and any future platform (Wayland, etc.).
/// Tests here are parity tests — they must produce identical results
/// to the original `wm.rs` behavior.

use crate::core::geometry::{Gaps};

// ── Floating policy ────────────────────────────────────────────────────────

/// Window types that should always float.  These are EWMH dialog-like types,
/// utility/tool windows, menus, popups, notifications, and splash screens.
/// Policy: the WM never tiles these because they have semantic meaning
/// independent of workspace layout (dialogs are transient, menus are ephemeral,
/// notifications are overlays).
pub const ALWAYS_FLOAT_TYPES: &[WinType] = &[
    WinType::Dialog,
    WinType::Utility,
    WinType::Toolbar,
    WinType::Menu,
    WinType::DropdownMenu,
    WinType::PopupMenu,
    WinType::Tooltip,
    WinType::Notification,
    WinType::Splash,
];

/// Whether an automatic property update may change a client's floating mode.
/// A manual Super+W toggle takes precedence for the rest of the window's
/// lifetime: GTK4 clients in particular refresh `WM_NORMAL_HINTS` right after
/// a resize, and re-running the policy on that notification would immediately
/// undo the user's choice.  Without a manual choice, only apply a real change.
///
/// **parity test:** this function must return exactly the same value as the
/// original `should_apply_float_policy()` in `wm.rs`.
pub fn should_apply_float_policy(user_choice: Option<bool>, policy: bool, current: bool) -> bool {
    user_choice.is_none() && policy != current
}

/// Whether an automatic property update determines that a client should float.
///
/// EWMH dialog-like window types, transient/parent-child windows and modal
/// windows float; so do windows whose size hints allow exactly one size (fixed
/// size), like updater popups that forget to set an EWMH window type.
///
/// **parity test:** this function must return exactly the same value as the
/// original `wants_floating()` in `wm.rs` given identical inputs.
pub fn wants_floating_policy(
    win_type: WinType,
    has_transient_parent: bool,
    is_modal: bool,
    has_fixed_size: bool,
) -> bool {
    ALWAYS_FLOAT_TYPES.contains(&win_type)
        || has_transient_parent
        || is_modal
        || has_fixed_size
}

/// Whether the size hints specify a fixed, non-resizable size.
/// True when both dimensions have min == max > 0, meaning the client
/// publishes the same value for min, max, and requested size.  This is
/// deliberately app-agnostic: any client publishing the same hints gets
/// the same treatment.
pub fn has_fixed_size(min_w: i32, min_h: i32, max_w: i32, max_h: i32) -> bool {
    min_w > 0 && min_h > 0 && max_w == min_w && max_h == min_h
}

// ── Gap policy ──────────────────────────────────────────────────────────────

/// The effective gaps for a monitor, given the number of tiled windows.
/// Implements dwm's `getgaps()` / `effective_gaps()`:
/// - When gaps are disabled, all gap values are zero.
/// - Smart-gaps: when there is exactly one tiled window, outer gaps collapse
///   to zero (the single window fills the tile area fully).  Inner gaps remain.
///
/// **parity test:** must return exactly the same `Gaps` as `effective_gaps_for()`
/// in `wm.rs` for identical inputs.
pub fn effective_gaps_for(
    enabled: bool,
    smart_gaps: bool,
    tiled_count: usize,
    outer_h: i32,
    outer_v: i32,
    inner_h: i32,
    inner_v: i32,
) -> Gaps {
    if !enabled {
        return Gaps::default();
    }
    let outer = !(smart_gaps && tiled_count == 1);
    Gaps {
        oh: if outer { outer_h } else { 0 },
        ov: if outer { outer_v } else { 0 },
        ih: inner_h,
        iv: inner_v,
    }
}

// ── Visibility policy ──────────────────────────────────────────────────────

/// Whether a client is visible on its monitor: sticky (always visible), or
/// its tags intersect the monitor's active tag set.  Hidden clients are
/// always considered not visible (even if they are sticky or on the right
/// tag).
pub fn is_visible(sticky: bool, tags: u32, monitor_tags: u32, hidden: bool) -> bool {
    (sticky || tags & monitor_tags != 0) && !hidden
}

// ── Fullscreen mapping policy ──────────────────────────────────────────────

/// Whether a client may be mapped while a fullscreen client owns its monitor.
/// Every fullscreen client stays mapped (they form a stack, newest on top).
/// All other clients, including floating overlays and PiP wallpaper, stay
/// unmapped until fullscreen ends.
///
/// **parity test:** must return exactly the same value as `map_allowed()`
/// in `wm.rs` for identical inputs.
pub fn map_allowed(fullscreen: bool, fs_owner: Option<u64>, target_window: u64) -> bool {
    fs_owner.is_none_or(|owner| owner == target_window || fullscreen)
}

// ── Border policy ──────────────────────────────────────────────────────────

/// The border width for a client.  Fullscreen clients cover the whole monitor,
/// so they get no frame.  Sticky windows with the `below` flag (e.g. PiP as
/// wallpaper) also get no border since they act as the desktop background.
pub fn client_border(fullscreen: bool, below: bool, sticky: bool, norm_border: i32) -> i32 {
    if fullscreen || (below && sticky) { 0 } else { norm_border }
}

// ── Client size policy ─────────────────────────────────────────────────────

/// Whether the size hints request a window that covers most of the work area,
/// like a fullscreen window that forgot to set `_NET_WM_STATE_FULLSCREEN`.
/// Such windows are tiled instead of floating so they do not cover the bar
/// and the whole monitor.
///
/// The 90% threshold matches the original `wm.rs` implementation.
pub fn requests_fullscreen_size(
    requested_w: Option<i32>,
    requested_h: Option<i32>,
    min_w: i32,
    min_h: i32,
    work_w: i32,
    work_h: i32,
) -> bool {
    let rw = requested_w.unwrap_or(0);
    let rh = requested_h.unwrap_or(0);
    let w = rw.max(min_w);
    let h = rh.max(min_h);
    w > 0
        && h > 0
        && w as f64 >= work_w as f64 * 0.9
        && h as f64 >= work_h as f64 * 0.9
}

// ── Selection policy ───────────────────────────────────────────────────────

/// Selection inheritance policy.  When the currently selected window of a
/// monitor is no longer valid (unmanaged, PiP wallpaper, hidden), the
/// selection falls back to the first window in the stack order.
///
/// The selection is kept only if the current selected window is still a
/// managed client on this monitor, is not a PiP wallpaper, and is visible.
///
/// **parity test:** the kept/not-kept decision must match the original
/// `ensure_sel()` logic exactly.
pub fn should_keep_selection(
    current_selected: Option<u64>,
    is_managed: bool,
    on_correct_monitor: bool,
    is_not_pip_wallpaper: bool,
    is_visible: bool,
) -> bool {
    if let Some(_sel) = current_selected {
        is_managed && on_correct_monitor && is_not_pip_wallpaper && is_visible
    } else {
        false
    }
}

// ── Selection fallback policy ──────────────────────────────────────────────

/// Client state needed by selection/fullscreen policy functions.
/// Policy does not depend on wm.rs's `Client` type directly.
/// Callers in wm.rs extract these fields and pass them to policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientState {
    /// The X11 window ID.
    pub win: u64,
    /// Monitor index.
    pub mon: usize,
    /// Whether this is a PiP wallpaper (must not be selected).
    pub pip_wallpaper: bool,
    /// Whether this client is fullscreen.
    pub fullscreen: bool,
}

/// Focus choice shared by X11 and Wayland.
///
/// `ordered` lists every candidate in stacking order (newest first) with
/// whether it is currently eligible to take focus.  `current` is kept while it
/// is eligible, wherever it sits in the order; otherwise the first eligible
/// candidate wins.  Candidates the caller left out count as ineligible.
///
/// The iterator is consumed without allocating, so this is cheap to call on
/// every focus-relevant event.
pub fn choose_focus<T: Copy + PartialEq>(
    current: Option<T>,
    ordered: impl IntoIterator<Item = (T, bool)>,
) -> Option<T> {
    let mut first = None;
    for (candidate, eligible) in ordered {
        if !eligible {
            continue;
        }
        if Some(candidate) == current {
            return Some(candidate);
        }
        if first.is_none() {
            first = Some(candidate);
        }
    }
    first
}

/// Find the next index in `candidates` to cycle to from `current`.
///
/// When `current` is in the list, advance one position: forward (+1) for
/// positive `direction` or backward (-1) for negative `direction`, wrapping
/// around the list edges.
///
/// When `current` is not in the list (e.g. hidden behind fullscreen), pick
/// the first candidate (index 0) for forward cycling or the last candidate
/// for backward cycling — matching the X11 `focusstack()` semantics where
/// a hidden selection starts from the top of the candidate stack.
///
/// Returns `None` for an empty list.
pub fn focus_cycle_index<T: PartialEq>(
    candidates: &[T],
    current: Option<T>,
    direction: i32,
) -> Option<usize> {
    let len = candidates.len();
    if len == 0 {
        return None;
    }
    let pos = current.and_then(|cur| candidates.iter().position(|c| *c == cur));
    Some(match pos {
        Some(idx) if direction > 0 => (idx + 1) % len,
        Some(idx) => (idx + len - 1) % len,
        // Current is hidden (e.g. behind fullscreen): start at the top for
        // forward cycling or the bottom for backward cycling.
        None if direction > 0 => 0,
        None => len - 1,
    })
}

// ── Fullscreen filtering policy ────────────────────────────────────────────

/// Fullscreen windows on a monitor: list of (index, window_id) for
/// clients that are fullscreen and visible on the given monitor.
///
/// `visible_fn` is the result of calling `policy::is_visible` on each client.
/// The caller iterates the client list and passes each client's visibility
/// result via the `visible_fn`.
///
/// **parity test:** returns the same list as `fullscreen_windows()`
/// in `wm.rs` for identical inputs.
pub fn fullscreen_windows_on_monitor(
    clients: &[ClientState],
    mi: usize,
    visible_fn: impl Fn(usize, &ClientState) -> bool,
) -> Vec<(usize, u64)> {
    clients
        .iter()
        .enumerate()
        .filter(|(idx, s)| s.fullscreen && s.mon == mi && visible_fn(*idx, s))
        .map(|(idx, s)| (idx, s.win))
        .collect()
}

// ── WinType ────────────────────────────────────────────────────────────────

/// EWMH window type.  Copied from `wm.rs` as an opaque enumeration so that
/// policy tests do not need X11/wm imports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinType {
    Normal,
    Dialog,
    Utility,
    Toolbar,
    Menu,
    DropdownMenu,
    PopupMenu,
    Tooltip,
    Notification,
    Splash,
    Dock,
    Desktop,
    Combo,
    Dnd,
}

// ── Parity tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {

    use super::*;

    // ── wants_floating_policy parity tests ────────────────────────────────

    #[test]
    fn floating_policy_always_floats_dialog_types() {
        for t in ALWAYS_FLOAT_TYPES {
            assert!(
                wants_floating_policy(*t, false, false, false),
                "{t:?} should always float"
            );
        }
        // Normal and Dock must NOT float by type alone.
        assert!(!wants_floating_policy(WinType::Normal, false, false, false));
        assert!(!wants_floating_policy(WinType::Dock, false, false, false));
        assert!(!wants_floating_policy(WinType::Desktop, false, false, false));
    }

    #[test]
    fn floating_policy_transient_parent_makes_float() {
        assert!(wants_floating_policy(WinType::Normal, true, false, false));
    }

    #[test]
    fn floating_policy_modal_makes_float() {
        assert!(wants_floating_policy(WinType::Normal, false, true, false));
    }

    #[test]
    fn floating_policy_fixed_size_makes_float() {
        assert!(wants_floating_policy(WinType::Normal, false, false, true));
    }

    #[test]
    fn floating_policy_normal_no_transient_no_modal_no_fixed_does_not_float() {
        assert!(!wants_floating_policy(WinType::Normal, false, false, false));
    }

    #[test]
    fn floating_policy_combo_and_dnd_do_not_float() {
        assert!(!wants_floating_policy(WinType::Combo, false, false, false));
        assert!(!wants_floating_policy(WinType::Dnd, false, false, false));
    }

    // ── has_fixed_size parity tests ────────────────────────────────────────

    #[test]
    fn has_fixed_size_requires_all_equal_positive() {
        assert!(has_fixed_size(200, 150, 200, 150));
        assert!(has_fixed_size(1, 1, 1, 1));
    }

    #[test]
    fn has_fixed_size_fails_when_any_zero() {
        assert!(!has_fixed_size(0, 150, 0, 150));
        assert!(!has_fixed_size(200, 0, 200, 0));
        assert!(!has_fixed_size(200, 150, 0, 150));
    }

    #[test]
    fn has_fixed_size_fails_when_min_neq_max() {
        assert!(!has_fixed_size(100, 100, 200, 100));
        assert!(!has_fixed_size(100, 100, 100, 200));
        assert!(!has_fixed_size(0, 0, 200, 150));
    }

    // ── effective_gaps_for parity tests ────────────────────────────────────

    #[test]
    fn effective_gaps_disabled_yields_zero() {
        let g = effective_gaps_for(false, true, 1, 10, 10, 5, 5);
        assert_eq!(g, Gaps { oh: 0, ov: 0, ih: 0, iv: 0 });
    }

    #[test]
    fn effective_gaps_smart_gaps_collapses_outer_on_single() {
        let g = effective_gaps_for(true, true, 1, 10, 20, 5, 5);
        assert_eq!(g, Gaps { oh: 0, ov: 0, ih: 5, iv: 5 });
    }

    #[test]
    fn effective_gaps_no_smart_gaps_keeps_outer_on_single() {
        let g = effective_gaps_for(true, false, 1, 10, 20, 5, 5);
        assert_eq!(g, Gaps { oh: 10, ov: 20, ih: 5, iv: 5 });
    }

    #[test]
    fn effective_gaps_multiple_windows_keeps_all() {
        let g = effective_gaps_for(true, true, 2, 10, 20, 5, 5);
        assert_eq!(g, Gaps { oh: 10, ov: 20, ih: 5, iv: 5 });
        let g3 = effective_gaps_for(true, true, 5, 10, 20, 5, 5);
        assert_eq!(g3, Gaps { oh: 10, ov: 20, ih: 5, iv: 5 });
    }

    /// When there are zero tiled windows (all floating), outer gaps remain.
    /// The smart-gaps collapse only triggers at count == 1.
    #[test]
    fn effective_gaps_no_windows_keeps_all_gaps() {
        let g = effective_gaps_for(true, true, 0, 10, 20, 5, 5);
        assert_eq!(g, Gaps { oh: 10, ov: 20, ih: 5, iv: 5 });
    }

    // ── map_allowed parity tests ──────────────────────────────────────────

    #[test]
    fn map_allowed_no_fullscreen_allows_visible() {
        assert!(map_allowed(false, None, 1));
        assert!(map_allowed(false, None, 2));
    }

    #[test]
    fn map_allowed_with_fullstack_allows_all_fullscreen() {
        assert!(map_allowed(true, Some(1), 1));
        assert!(map_allowed(true, Some(1), 2));
    }

    #[test]
    fn map_allowed_with_fullstack_blocks_non_fullscreen() {
        assert!(!map_allowed(false, Some(1), 2));
        assert!(!map_allowed(false, Some(1), 3));
    }

    // ── is_visible parity tests ───────────────────────────────────────────

    #[test]
    fn is_visible_sticky_always_visible() {
        assert!(is_visible(true, 0, 0, false));
    }

    #[test]
    fn is_visible_tag_match_makes_visible() {
        assert!(is_visible(false, 0b101, 0b101, false));
        assert!(is_visible(false, 0b101, 0b100, false)); // common bit set
    }

    #[test]
    fn is_visible_tag_no_match_not_visible() {
        assert!(!is_visible(false, 0b001, 0b110, false));
    }

    #[test]
    fn is_visible_hidden_always_hidden() {
        assert!(!is_visible(true, 0b101, 0b101, true));
    }

    // ── client_border parity tests ────────────────────────────────────────

    #[test]
    fn client_border_fullscreen_no_border() {
        assert_eq!(client_border(true, false, false, 3), 0);
    }

    #[test]
    fn client_border_below_sticky_no_border() {
        assert_eq!(client_border(false, true, true, 3), 0);
    }

    #[test]
    fn client_border_normal_gets_norm_border() {
        assert_eq!(client_border(false, false, false, 3), 3);
        assert_eq!(client_border(false, true, false, 5), 5);
        assert_eq!(client_border(false, false, true, 5), 5);
    }

    // ── requests_fullscreen_size parity tests ─────────────────────────────

    #[test]
    fn requests_fullscreen_size_above_90_threshold() {
        // 900/1000 = 90% and 630/700 = 90%
        assert!(requests_fullscreen_size(Some(900), Some(630), 100, 100, 1000, 700));
    }

    #[test]
    fn requests_fullscreen_size_below_90_threshold() {
        assert!(!requests_fullscreen_size(Some(800), Some(400), 100, 100, 1000, 700));
    }

    #[test]
    fn requests_fullscreen_size_uses_min_when_no_requested() {
        // 900/1000 = 90% and 630/700 = 90%
        assert!(requests_fullscreen_size(None, None, 900, 630, 1000, 700));
        assert!(!requests_fullscreen_size(None, None, 0, 0, 1000, 700));
    }

    // ── should_apply_float_policy parity tests ────────────────────────────

    #[test]
    fn float_policy_applies_when_no_user_choice_and_changed() {
        assert!(should_apply_float_policy(None, true, false));
        assert!(should_apply_float_policy(None, false, true));
    }

    #[test]
    fn float_policy_skips_when_no_change() {
        assert!(!should_apply_float_policy(None, true, true));
        assert!(!should_apply_float_policy(None, false, false));
    }

    #[test]
    fn float_policy_respects_user_choice() {
        assert!(!should_apply_float_policy(Some(true), false, true));
        assert!(!should_apply_float_policy(Some(false), true, false));
    }

    // ── should_keep_selection parity tests ────────────────────────────────

    #[test]
    fn keep_selection_all_conditions_met() {
        assert!(should_keep_selection(
            Some(1), true, true, true, true
        ));
    }

    #[test]
    fn keep_selection_fails_on_each_condition() {
        assert!(!should_keep_selection(Some(1), false, true, true, true));
        assert!(!should_keep_selection(Some(1), true, false, true, true));
        assert!(!should_keep_selection(Some(1), true, true, false, true));
        assert!(!should_keep_selection(Some(1), true, true, true, false));
    }

    #[test]
    fn keep_selection_no_current_selection_returns_false() {
        assert!(!should_keep_selection(None, true, true, true, true));
    }

    // ── ALWAYS_FLOAT_TYPES completeness ──────────────────────────────────

    #[test]
    fn all_non_float_types_excluded_from_always_float() {
        for t in [
            WinType::Normal,
            WinType::Dock,
            WinType::Desktop,
            WinType::Combo,
            WinType::Dnd,
        ] {
            assert!(
                !ALWAYS_FLOAT_TYPES.contains(&t),
                "{t:?} must not be in ALWAYS_FLOAT_TYPES"
            );
        }
        assert_eq!(
            ALWAYS_FLOAT_TYPES.len(),
            9,
            "ALWAYS_FLOAT_TYPES must have exactly 9 entries"
        );
    }

    // ── choose_focus tests ─────────────────────────────────────────────────

    #[test]
    fn choose_focus_keeps_eligible_current_even_when_not_first() {
        let order = [(1u64, true), (2, true), (3, true)];
        assert_eq!(choose_focus(Some(3), order), Some(3));
    }

    #[test]
    fn choose_focus_falls_back_to_first_eligible_in_stack_order() {
        // Divergent from tree order: the stack says 4 before 2.
        let order = [(4u64, true), (2, true), (1, true)];
        assert_eq!(choose_focus(Some(9), order), Some(4));
        assert_eq!(choose_focus(None, order), Some(4));
    }

    #[test]
    fn choose_focus_skips_ineligible_candidates() {
        // Floating-but-visible is eligible; hidden, off-tag or pip is not.
        let order = [(1u64, false), (2, false), (3, true)];
        assert_eq!(choose_focus(Some(1), order), Some(3));
    }

    #[test]
    fn choose_focus_drops_ineligible_current() {
        let order = [(1u64, true), (2, false)];
        assert_eq!(choose_focus(Some(2), order), Some(1));
    }

    #[test]
    fn choose_focus_none_when_no_candidate_eligible() {
        let order = [(1u64, false), (2, false)];
        assert_eq!(choose_focus(Some(1), order), None);
        assert_eq!(choose_focus::<u64>(None, std::iter::empty()), None);
    }

    #[test]
    fn choose_focus_is_stable_on_repeated_calls() {
        let order = [(5u64, true), (6, true)];
        let first = choose_focus(Some(6), order);
        assert_eq!(first, Some(6));
        assert_eq!(choose_focus(first, order), Some(6));
    }

    // ── fullscreen_windows_on_monitor parity tests ─────────────────────────

    #[test]
    fn fullscreen_windows_returns_only_visible_fullscreen() {
        let clients = vec![
            ClientState { win: 1, mon: 0, pip_wallpaper: false, fullscreen: true },
            ClientState { win: 2, mon: 0, pip_wallpaper: false, fullscreen: true },
            ClientState { win: 3, mon: 0, pip_wallpaper: false, fullscreen: false },
            ClientState { win: 4, mon: 1, pip_wallpaper: false, fullscreen: true }, // different monitor
        ];
        // All on mon 0 visible except win 3 (not fullscreen)
        let result = fullscreen_windows_on_monitor(&clients, 0, |_idx, s| {
            s.win != 1 // simulate win 1 is hidden
        });
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, 1); // index 1 = win 2
        assert_eq!(result[0].1, 2);

        // All fullscreen on mon 0 visible
        let result2 = fullscreen_windows_on_monitor(&clients, 0, |_idx, _s| true);
        assert_eq!(result2.len(), 2);
        assert_eq!(result2[0].0, 0); assert_eq!(result2[0].1, 1);
        assert_eq!(result2[1].1, 2);
    }

    #[test]
    fn fullscreen_windows_on_monitor_empty_when_none_fullscreen() {
        let clients = vec![
            ClientState { win: 1, mon: 0, pip_wallpaper: false, fullscreen: false },
            ClientState { win: 2, mon: 0, pip_wallpaper: false, fullscreen: false },
        ];
        let result = fullscreen_windows_on_monitor(&clients, 0, |_idx, _s| true);
        assert!(result.is_empty());
    }

    #[test]
    fn fullscreen_windows_on_monitor_cross_monitor() {
        let clients = vec![
            ClientState { win: 1, mon: 0, pip_wallpaper: false, fullscreen: true },
            ClientState { win: 2, mon: 1, pip_wallpaper: false, fullscreen: true },
            ClientState { win: 3, mon: 1, pip_wallpaper: false, fullscreen: true },
        ];
        let result0 = fullscreen_windows_on_monitor(&clients, 0, |_idx, _s| true);
        assert_eq!(result0.len(), 1);
        assert_eq!(result0[0].1, 1);
        let result1 = fullscreen_windows_on_monitor(&clients, 1, |_idx, _s| true);
        assert_eq!(result1.len(), 2);
        assert_eq!(result1[0].1, 2);
        assert_eq!(result1[1].1, 3);
    }

    // ── focus_cycle_index tests ──────────────────────────────────────────

    #[test]
    fn focus_cycle_index_forward_advances_one_position() {
        let cands = [1u64, 2, 3, 4];
        assert_eq!(focus_cycle_index(&cands, Some(1), 1), Some(1));
        assert_eq!(focus_cycle_index(&cands, Some(4), 1), Some(0)); // wrap
    }

    #[test]
    fn focus_cycle_index_backward_advances_one_position() {
        let cands = [1u64, 2, 3, 4];
        assert_eq!(focus_cycle_index(&cands, Some(1), -1), Some(3)); // wrap
        assert_eq!(focus_cycle_index(&cands, Some(4), -1), Some(2));
    }

    #[test]
    fn focus_cycle_index_hidden_current_starts_top_or_bottom() {
        let cands = [1u64, 2, 3, 4];
        assert_eq!(focus_cycle_index(&cands, Some(99), 1), Some(0)); // forward from hidden
        assert_eq!(focus_cycle_index(&cands, Some(99), -1), Some(3)); // backward from hidden
    }

    #[test]
    fn focus_cycle_index_two_candidates_alternate() {
        let cands = [1u64, 2];
        assert_eq!(focus_cycle_index(&cands, Some(1), 1), Some(1));
        assert_eq!(focus_cycle_index(&cands, Some(2), 1), Some(0));
        // Backward: from index 1 → index 0, from index 0 → index 1
        assert_eq!(focus_cycle_index(&cands, Some(2), -1), Some(0));
        assert_eq!(focus_cycle_index(&cands, Some(1), -1), Some(1));
    }

    #[test]
    fn focus_cycle_index_negative_direction_backwards() {
        let cands = [1u64, 2, 3];
        assert_eq!(focus_cycle_index(&cands, Some(3), -1), Some(1));
        assert_eq!(focus_cycle_index(&cands, Some(2), -1), Some(0));
        assert_eq!(focus_cycle_index(&cands, Some(1), -1), Some(2));
    }

    #[test]
    fn focus_cycle_index_no_focus_falls_through() {
        // No current focus: forward cycling goes to newest (index 0)
        let cands = [1u64, 2, 3];
        assert_eq!(focus_cycle_index(&cands, None, 1), Some(0));
        assert_eq!(focus_cycle_index(&cands, None, -1), Some(2));
    }

    #[test]
    fn focus_cycle_index_empty_list_is_none() {
        let cands: [u64; 0] = [];
        assert_eq!(focus_cycle_index(&cands, None, 1), None);
        assert_eq!(focus_cycle_index(&cands, Some(1), -1), None);
    }
}
