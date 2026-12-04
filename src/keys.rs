use x11::keysym::*;

pub const MOD_SHIFT: u16 = 1 << 0;
pub const MOD_CONTROL: u16 = 1 << 2;
pub const MOD_1: u16 = 1 << 3;
pub const MOD_4: u16 = 1 << 6;

pub const TAG_COUNT: u32 = 5;
pub const TAGMASK: u32 = (1 << TAG_COUNT) - 1;

/// Which gap values an `IncrGaps` key changes, as in dwm's vanitygaps keys.
#[derive(Clone, Copy, Debug)]
pub enum GapScope {
    All,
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

#[derive(Clone, Copy, Debug)]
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
    Spawn(&'static str),
}

#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub mods: u16,
    pub keysym: u32,
    pub action: Action,
}

const TAG_KEYSYMS: [u32; 9] = [XK_1, XK_2, XK_3, XK_4, XK_5, XK_6, XK_7, XK_8, XK_9];

fn tag_keys(keys: &mut Vec<Key>) {
    // Only TAG_COUNT tags exist; Mod+6..9 are left free for the gap keys.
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

/// Directional move/resize keys, in `i` (top), `j` (left), `k` (bottom),
/// `l` (right) order.
const WINDOW_KEYSYMS: [u32; 4] = [XK_i, XK_j, XK_k, XK_l];
const WINDOW_DIRECTIONS: [Direction; 4] = [
    Direction::Top,
    Direction::Left,
    Direction::Bottom,
    Direction::Right,
];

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
            action: Spawn("/usr/bin/pactl set-sink-volume 0 -5%"),
        },
        Key {
            mods: 0,
            keysym: XF86XK_AudioMute,
            action: Spawn("/usr/bin/pactl set-sink-mute 0 toggle"),
        },
        Key {
            mods: 0,
            keysym: XF86XK_AudioRaiseVolume,
            action: Spawn("/usr/bin/pactl set-sink-volume 0 +5%"),
        },
        Key {
            mods: 0,
            keysym: XF86XK_MonBrightnessUp,
            action: Spawn("/usr/bin/light -A 5"),
        },
        Key {
            mods: 0,
            keysym: XF86XK_MonBrightnessDown,
            action: Spawn("/usr/bin/light -U 5"),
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
            action: Spawn("nemo"),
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
        // Win+Space belongs to XKB's grp:win_space_toggle option. Grabbing it
        // here made rwm run setxkbmap too, which reset the group right after
        // XKB switched it to Thai.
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
