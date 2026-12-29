/// Shared action vocabulary and keymap types, extracted from `keys.rs`.
///
/// Zero X11/XKB imports.  Keysym constants are defined here as plain `u32`
/// values (identical to the C header values from `x11::keysymdef.h`) so pure
/// Rust unit tests can exercise `bindings()` without needing X11 at all.  The
/// platform-specific layer (`keys.rs`) re-exports both these types and the
/// real `x11::keysym` constants.

// ── X11 keysym values (from x11::keysym, crate 2.21.0) ──────────────────────

// Digits 1–9
pub const XK_1: u32 = 0x31;
pub const XK_2: u32 = 0x32;
pub const XK_3: u32 = 0x33;
pub const XK_4: u32 = 0x34;
pub const XK_5: u32 = 0x35;
pub const XK_6: u32 = 0x36;
pub const XK_7: u32 = 0x37;
pub const XK_8: u32 = 0x38;
pub const XK_9: u32 = 0x39;
pub const XK_0: u32 = 0x30;

// Latin letters
pub const XK_a: u32 = 0x61;
pub const XK_b: u32 = 0x62;
pub const XK_c: u32 = 0x63;
pub const XK_d: u32 = 0x64;
pub const XK_e: u32 = 0x65;
pub const XK_f: u32 = 0x66;
pub const XK_h: u32 = 0x68;
pub const XK_i: u32 = 0x69;
pub const XK_j: u32 = 0x6a;
pub const XK_k: u32 = 0x6b;
pub const XK_l: u32 = 0x6c;
pub const XK_o: u32 = 0x6f;
pub const XK_q: u32 = 0x71;
pub const XK_r: u32 = 0x72;
pub const XK_s: u32 = 0x73;
pub const XK_t: u32 = 0x74;
pub const XK_v: u32 = 0x76;
pub const XK_w: u32 = 0x77;

// Punctuation used in bindings
pub const XK_comma: u32 = 0x2c;  // ,
pub const XK_period: u32 = 0x2e; // .
pub const XK_Return: u32 = 0xff0d;
pub const XK_BackSpace: u32 = 0xff08;
pub const XK_Tab: u32 = 0xff09;
pub const XK_equal: u32 = 0x3d; // =
pub const XK_minus: u32 = 0x2d; // -

// Cursor keys
pub const XK_Left: u32 = 0xff51;
pub const XK_Right: u32 = 0xff53;

// XF86 media keys
pub const XF86XK_AudioLowerVolume: u32 = 0x1008ff11;
pub const XF86XK_AudioMute: u32 = 0x1008ff12;
pub const XF86XK_AudioRaiseVolume: u32 = 0x1008ff13;
pub const XF86XK_MonBrightnessUp: u32 = 0x1008ff02;
pub const XF86XK_MonBrightnessDown: u32 = 0x1008ff03;

// ── Type definitions ────────────────────────────────────────────────────────

/// Modifier masks, matching X11's state bits.
pub const MOD_SHIFT: u16 = 1 << 0;
pub const MOD_CONTROL: u16 = 1 << 2;
pub const MOD_1: u16 = 1 << 3;
pub const MOD_4: u16 = 1 << 6;

/// Number of workspace tags.
pub const TAG_COUNT: u32 = 5;
/// Bitmask covering all tags.
pub const TAGMASK: u32 = (1 << TAG_COUNT) - 1;

/// Which gap values an `IncrGaps` key changes, as in dwm's vanitygaps keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapScope {
    All,
    #[allow(dead_code)]
    Inner,
    Outer,
    InnerH,
    InnerV,
    OuterH,
    OuterV,
}

/// A screen direction for the keyboard move/resize bindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Top,
    Left,
    Bottom,
    Right,
}

impl Direction {
    /// The edges this direction resizes, as `(left, right, top, bottom)`.
    pub fn edges(self) -> (bool, bool, bool, bool) {
        match self {
            Direction::Top => (false, false, true, false),
            Direction::Left => (true, false, false, false),
            Direction::Bottom => (false, false, false, true),
            Direction::Right => (false, true, false, false),
        }
    }

    /// Offset for `step` pixels toward this direction. Resizing uses it on the
    /// direction's edge; moving applies it to the window as a whole.
    pub fn delta(self, step: i32) -> (i32, i32) {
        match self {
            Direction::Top => (0, -step),
            Direction::Left => (-step, 0),
            Direction::Bottom => (0, step),
            Direction::Right => (step, 0),
        }
    }
}

/// Actions that can be triggered by keybindings or programmatic calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    View(u32),
    ToggleView(u32),
    Tag(u32),
    ToggleTag(u32),
    ViewAll,
    TagAll,
    ViewPrev,
    ShiftView(i32),
    FocusStack(i32),
    #[allow(dead_code)]
    MoveStack(i32),
    Zoom,
    ToggleFloating,
    ToggleFullScreen,
    /// Unmap (iconify) the focused window.
    Iconify,
    /// Map the most recently iconified window again.
    Deiconify,
    KillClient,
    ForceKillClient,
    FocusMon(i32),
    TagMon(i32),
    ToggleBar,
    ToggleGaps,
    DefaultGaps,
    IncrGaps(GapScope, i32),
    /// Grow (`amount > 0`) or shrink (`amount < 0`) the focused window on one
    /// edge. Tiled windows move their tree boundary; floating windows resize.
    ResizeWindow(Direction, i32),
    /// Move the focused window one step. Tiled windows swap with the neighbour
    /// in that direction; floating windows move by a fixed pixel step.
    MoveWindow(Direction),
    Restart,
    Finder,
    FinderOcr,
    ClipboardToggle,
    VolumeDown,
    VolumeUp,
    VolumeMute,
    BrightnessDown,
    BrightnessUp,
    Spawn(&'static str),
}

/// Actions supported by the Wayland implementation.  Unsupported actions
/// are forwarded to the client so they are not silently dropped by a
/// binding match.
impl Action {
    /// Returns `true` if this compositor handles this action natively.
    pub fn is_wayland_supported(self) -> bool {
        matches!(
            self,
            Action::FocusStack(_) | Action::KillClient | Action::ToggleFullScreen
        )
    }
}

/// A single keybinding: modifier mask, keysym, and action.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub mods: u16,
    pub keysym: u32,
    pub action: Action,
}

// ── Keysym arrays for tag/window key generators ─────────────────────────────

/// Keysyms used by `tag_keys()`.
const TAG_KEYSYMS: [u32; 9] = [
    XK_1, XK_2, XK_3, XK_4, XK_5, XK_6, XK_7, XK_8, XK_9,
];

/// Directional window keysyms: `i`=top, `j`=left, `k`=bottom, `l`=right.
const WINDOW_KEYSYMS: [u32; 4] = [XK_i, XK_j, XK_k, XK_l];
const WINDOW_DIRECTIONS: [Direction; 4] = [
    Direction::Top,
    Direction::Left,
    Direction::Bottom,
    Direction::Right,
];

fn tag_keys(keys: &mut Vec<Key>) {
    for (i, &sym) in TAG_KEYSYMS.iter().take(TAG_COUNT as usize).enumerate() {
        let bit = 1u32 << i;
        keys.push(Key {
            mods: MOD_4,
            keysym: sym,
            action: Action::View(bit),
        });
        keys.push(Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: sym,
            action: Action::ToggleView(bit),
        });
        keys.push(Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: sym,
            action: Action::Tag(bit),
        });
        keys.push(Key {
            mods: MOD_4 | MOD_CONTROL | MOD_SHIFT,
            keysym: sym,
            action: Action::ToggleTag(bit),
        });
    }
}

fn window_keys(keys: &mut Vec<Key>) {
    use Action::*;
    for (&sym, dir) in WINDOW_KEYSYMS.iter().zip(WINDOW_DIRECTIONS) {
        keys.push(Key {
            mods: MOD_4,
            keysym: sym,
            action: MoveWindow(dir),
        });
        keys.push(Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: sym,
            action: ResizeWindow(dir, 1),
        });
        keys.push(Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: sym,
            action: ResizeWindow(dir, -1),
        });
    }
}

/// Bindings in dwm config.def.h order. Every matching binding runs, as in dwm.
pub fn bindings() -> Vec<Key> {
    use Action::*;
    let mut k = vec![
        Key {
            mods: 0,
            keysym: XF86XK_AudioLowerVolume,
            action: VolumeDown,
        },
        Key {
            mods: 0,
            keysym: XF86XK_AudioMute,
            action: VolumeMute,
        },
        Key {
            mods: 0,
            keysym: XF86XK_AudioRaiseVolume,
            action: VolumeUp,
        },
        Key {
            mods: 0,
            keysym: XF86XK_MonBrightnessUp,
            action: BrightnessUp,
        },
        Key {
            mods: 0,
            keysym: XF86XK_MonBrightnessDown,
            action: BrightnessDown,
        },
        Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: XK_s,
            action: Spawn("/home/hi/.config/AnDWM/scripts/bin/znap"),
        },
        Key {
            mods: MOD_4,
            keysym: XK_v,
            action: ClipboardToggle,
        },
        Key {
            mods: MOD_4,
            keysym: XK_Return,
            action: Spawn("kitty -1"),
        },
        Key {
            mods: MOD_4,
            keysym: XK_e,
            action: Spawn("arke"),
        },
        Key {
            mods: MOD_4,
            keysym: XK_b,
            action: Spawn("MOZ_X11_EGL=1 MOZ_USE_XINPUT2=1 zen-browser"),
        },
        Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: XK_c,
            action: Spawn("picom cursor toggle"),
        },
        Key {
            mods: MOD_4,
            keysym: XK_equal,
            action: Spawn("picom-zoom +0.2"),
        },
        Key {
            mods: MOD_4,
            keysym: XK_minus,
            action: Spawn("picom-zoom -0.2"),
        },
        Key {
            mods: MOD_4,
            keysym: XK_BackSpace,
            action: Spawn("picom-zoom 1"),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: XK_equal,
            action: Spawn("picom-zoom +0.4"),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: XK_minus,
            action: Spawn("picom-zoom -0.4"),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: XK_b,
            action: ToggleBar,
        },
        Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: XK_t,
            action: ToggleGaps,
        },
        Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: XK_d,
            action: IncrGaps(GapScope::All, -1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: XK_o,
            action: IncrGaps(GapScope::Outer, 1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL | MOD_SHIFT,
            keysym: XK_o,
            action: IncrGaps(GapScope::Outer, -1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: XK_6,
            action: IncrGaps(GapScope::InnerH, 1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL | MOD_SHIFT,
            keysym: XK_6,
            action: IncrGaps(GapScope::InnerH, -1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: XK_7,
            action: IncrGaps(GapScope::InnerV, 1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL | MOD_SHIFT,
            keysym: XK_7,
            action: IncrGaps(GapScope::InnerV, -1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: XK_8,
            action: IncrGaps(GapScope::OuterH, 1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL | MOD_SHIFT,
            keysym: XK_8,
            action: IncrGaps(GapScope::OuterH, -1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL,
            keysym: XK_9,
            action: IncrGaps(GapScope::OuterV, 1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL | MOD_SHIFT,
            keysym: XK_9,
            action: IncrGaps(GapScope::OuterV, -1),
        },
        Key {
            mods: MOD_4 | MOD_CONTROL | MOD_SHIFT,
            keysym: XK_d,
            action: DefaultGaps,
        },
        Key {
            mods: MOD_4,
            keysym: XK_Left,
            action: ShiftView(-1),
        },
        Key {
            mods: MOD_4,
            keysym: XK_Right,
            action: ShiftView(1),
        },
        Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: XK_Return,
            action: Zoom,
        },
        Key {
            mods: MOD_4,
            keysym: XK_w,
            action: ToggleFloating,
        },
        Key {
            mods: MOD_4,
            keysym: XK_f,
            action: ToggleFullScreen,
        },
        Key {
            mods: MOD_4,
            keysym: XK_h,
            action: Iconify,
        },
        Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: XK_h,
            action: Deiconify,
        },
        Key {
            mods: MOD_4,
            keysym: XK_Tab,
            action: ViewPrev,
        },
        Key {
            mods: MOD_1,
            keysym: XK_Tab,
            action: FocusStack(1),
        },
        Key {
            mods: MOD_1 | MOD_SHIFT,
            keysym: XK_Tab,
            action: FocusStack(-1),
        },
        Key {
            mods: MOD_4,
            keysym: XK_0,
            action: ViewAll,
        },
        Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: XK_0,
            action: TagAll,
        },
        Key {
            mods: MOD_4,
            keysym: XK_comma,
            action: FocusMon(-1),
        },
        Key {
            mods: MOD_4,
            keysym: XK_period,
            action: FocusMon(1),
        },
        Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: XK_comma,
            action: TagMon(-1),
        },
        Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: XK_period,
            action: TagMon(1),
        },
        Key {
            mods: MOD_4,
            keysym: XK_q,
            action: KillClient,
        },
        Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: XK_q,
            action: ForceKillClient,
        },
        Key {
            mods: MOD_4 | MOD_SHIFT,
            keysym: XK_r,
            action: Restart,
        },
        Key {
            mods: MOD_4,
            keysym: XK_a,
            action: Finder,
        },
        Key {
            mods: MOD_4,
            keysym: XK_s,
            action: FinderOcr,
        },
    ];
    window_keys(&mut k);
    tag_keys(&mut k);
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_count_and_action_mapping() {
        let keys = bindings();
        assert_eq!(keys.len(), 83);
        // Spot-check: first binding is VolumeDown
        assert!(matches!(keys[0].action, Action::VolumeDown));
        // Last bindings are from window_keys + tag_keys appended
        let last = keys.last().unwrap();
        assert!(matches!(last.action, Action::ToggleTag(_)));
    }

    #[test]
    fn key_struct_fields() {
        let k = Key {
            mods: MOD_4,
            keysym: XK_Return,
            action: Action::Spawn("kitty"),
        };
        assert_eq!(k.mods, MOD_4);
        assert_eq!(k.keysym, XK_Return);
        assert!(matches!(k.action, Action::Spawn("kitty")));
    }

    #[test]
    fn direction_edges_and_delta() {
        assert_eq!(Direction::Top.edges(), (false, false, true, false));
        assert_eq!(Direction::Left.edges(), (true, false, false, false));
        assert_eq!(Direction::Bottom.edges(), (false, false, false, true));
        assert_eq!(Direction::Right.edges(), (false, true, false, false));

        assert_eq!(Direction::Top.delta(20), (0, -20));
        assert_eq!(Direction::Left.delta(20), (-20, 0));
        assert_eq!(Direction::Bottom.delta(20), (0, 20));
        assert_eq!(Direction::Right.delta(20), (20, 0));
    }
}
