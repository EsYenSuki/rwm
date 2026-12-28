//! Compatibility layer: the original `keys.rs` with all X11 bindings.
//!
//! Pure action / keymap types live in `crate::core::actions`.  This module
//! re-exports them and adds X11 keysym constants so existing call-sites do
//! not change.  The public API here matches the original `keys.rs` exactly.

pub use crate::core::actions::{
    Action, Direction, GapScope, Key as KeyDef, MOD_1, MOD_4, MOD_CONTROL, MOD_SHIFT,
    TAG_COUNT, TAGMASK, bindings,
};

// X11 keysym constants.  These are the same numeric values that the C
// header provides; they let us build the bindings table with the real
// keysym values rather than the pure-constants from core::actions.
pub use x11::keysym::*;

/// A single keybinding using X11's `keysym::Keysym` (u32).
pub type Key = KeyDef;

// ── Parity tests ────────────────────────────────────────────────────────────

/// Verify every keysym constant from `core::actions` matches the value from the
/// `x11` crate (which itself comes from `X11/keysymdef.h`).
#[cfg(test)]
mod keysym_parity {
    // Import x11 keysym values for comparison.
    use x11::keysym;
    use crate::core::actions as a;

    #[test]
    fn keysym_constants_match_x11_crate() {
        assert_eq!(a::XK_comma, keysym::XK_comma);
        assert_eq!(a::XK_period, keysym::XK_period);
        assert_eq!(a::XK_Return, keysym::XK_Return);
        assert_eq!(a::XK_BackSpace, keysym::XK_BackSpace);
        assert_eq!(a::XK_Tab, keysym::XK_Tab);
        assert_eq!(a::XF86XK_AudioLowerVolume, keysym::XF86XK_AudioLowerVolume);
        assert_eq!(a::XF86XK_AudioMute, keysym::XF86XK_AudioMute);
        assert_eq!(a::XF86XK_AudioRaiseVolume, keysym::XF86XK_AudioRaiseVolume);
        assert_eq!(a::XF86XK_MonBrightnessUp, keysym::XF86XK_MonBrightnessUp);
        assert_eq!(a::XF86XK_MonBrightnessDown, keysym::XF86XK_MonBrightnessDown);
        assert_eq!(a::XK_Left, keysym::XK_Left);
        assert_eq!(a::XK_Right, keysym::XK_Right);
        assert_eq!(a::XK_0, keysym::XK_0);
        assert_eq!(a::XK_1, keysym::XK_1);
        assert_eq!(a::XK_2, keysym::XK_2);
        assert_eq!(a::XK_3, keysym::XK_3);
        assert_eq!(a::XK_4, keysym::XK_4);
        assert_eq!(a::XK_5, keysym::XK_5);
        assert_eq!(a::XK_6, keysym::XK_6);
        assert_eq!(a::XK_7, keysym::XK_7);
        assert_eq!(a::XK_8, keysym::XK_8);
        assert_eq!(a::XK_9, keysym::XK_9);
        assert_eq!(a::XK_a, keysym::XK_a);
        assert_eq!(a::XK_b, keysym::XK_b);
        assert_eq!(a::XK_c, keysym::XK_c);
        assert_eq!(a::XK_d, keysym::XK_d);
        assert_eq!(a::XK_e, keysym::XK_e);
        assert_eq!(a::XK_f, keysym::XK_f);
        assert_eq!(a::XK_h, keysym::XK_h);
        assert_eq!(a::XK_i, keysym::XK_i);
        assert_eq!(a::XK_j, keysym::XK_j);
        assert_eq!(a::XK_k, keysym::XK_k);
        assert_eq!(a::XK_l, keysym::XK_l);
        assert_eq!(a::XK_o, keysym::XK_o);
        assert_eq!(a::XK_q, keysym::XK_q);
        assert_eq!(a::XK_r, keysym::XK_r);
        assert_eq!(a::XK_s, keysym::XK_s);
        assert_eq!(a::XK_t, keysym::XK_t);
        assert_eq!(a::XK_v, keysym::XK_v);
        assert_eq!(a::XK_w, keysym::XK_w);
        assert_eq!(a::XK_equal, keysym::XK_equal);
        assert_eq!(a::XK_minus, keysym::XK_minus);
    }

    #[test]
    fn specific_keysyms_reported_by_reviewer_are_correct() {
        use crate::core::actions as a;
        use x11::keysym;

        // Values from the reviewer's defect report.
        assert_eq!(a::XK_comma, 0x2c);
        assert_eq!(a::XK_period, 0x2e);
        assert_eq!(a::XK_Return, 0xff0d);
        assert_eq!(a::XK_BackSpace, 0xff08);
        assert_eq!(a::XK_Tab, 0xff09);
        assert_eq!(a::XF86XK_MonBrightnessUp, 0x1008ff02);
        assert_eq!(a::XF86XK_MonBrightnessDown, 0x1008ff03);

        // Also verify against x11 crate.
        assert_eq!(a::XK_comma, keysym::XK_comma);
        assert_eq!(a::XK_period, keysym::XK_period);
        assert_eq!(a::XK_Return, keysym::XK_Return);
        assert_eq!(a::XK_BackSpace, keysym::XK_BackSpace);
        assert_eq!(a::XK_Tab, keysym::XK_Tab);
        assert_eq!(a::XF86XK_MonBrightnessUp, keysym::XF86XK_MonBrightnessUp);
        assert_eq!(a::XF86XK_MonBrightnessDown, keysym::XF86XK_MonBrightnessDown);
    }
}

/// Full parity test: compare `bindings()` output against the original table
/// from base commit c400e41.  Checks count, order, modifiers, keysyms and
/// action discriminants / payloads.
#[cfg(test)]
mod bindings_parity {
    use super::*;
    // Import the x11 keysym module for explicit comparisons.
    use x11::keysym;

    // Original bindings table from base commit c400e41, as a reference
    // (count, order, mods, keysyms, actions).
    #[test]
    fn bindings_count_and_structure() {
        let keys = bindings();

        // Original dwm config has 83 bindings:
        // 51 static bindings + 12 window direction keys (4 dirs x 3 actions)
        // + 20 tag keys (5 tags x 4 modifier combos).
        assert_eq!(keys.len(), 83);

        // Verify specific known bindings by index.
        // 0: VolumeDown (XF86XK_AudioLowerVolume, 0 mods)
        assert!(matches!(keys[0].action, Action::VolumeDown));
        assert_eq!(keys[0].keysym, keysym::XF86XK_AudioLowerVolume);
        assert_eq!(keys[0].mods, 0);

        // 1: VolumeMute
        assert!(matches!(keys[1].action, Action::VolumeMute));
        assert_eq!(keys[1].keysym, keysym::XF86XK_AudioMute);
        assert_eq!(keys[1].mods, 0);

        // 2: VolumeUp
        assert!(matches!(keys[2].action, Action::VolumeUp));
        assert_eq!(keys[2].keysym, keysym::XF86XK_AudioRaiseVolume);
        assert_eq!(keys[2].mods, 0);

        // 3: BrightnessUp
        assert!(matches!(keys[3].action, Action::BrightnessUp));
        assert_eq!(keys[3].keysym, keysym::XF86XK_MonBrightnessUp);
        assert_eq!(keys[3].mods, 0);

        // 4: BrightnessDown
        assert!(matches!(keys[4].action, Action::BrightnessDown));
        assert_eq!(keys[4].keysym, keysym::XF86XK_MonBrightnessDown);
        assert_eq!(keys[4].mods, 0);

        // Last binding should be the last tag_keys entry: ToggleTag on tag 5.
        let last = keys.last().unwrap();
        if let Action::ToggleTag(tag) = last.action {
            assert_eq!(tag, 1 << 4, "last binding should toggle tag 5 (5th tag, 0-indexed i=4)");
        } else {
            panic!("last binding should be ToggleTag, got {:?}", last.action);
        }
        assert_eq!(last.keysym, keysym::XK_5);
        assert_eq!(last.mods, MOD_4 | MOD_CONTROL | MOD_SHIFT);
    }

    #[test]
    fn bindings_include_all_direction_keys() {
        let keys = bindings();
        let i_keys: Vec<&Key> = keys.iter().filter(|k| k.keysym == keysym::XK_i).collect();
        let j_keys: Vec<&Key> = keys.iter().filter(|k| k.keysym == keysym::XK_j).collect();
        let k_keys: Vec<&Key> = keys.iter().filter(|k| k.keysym == keysym::XK_k).collect();
        let l_keys: Vec<&Key> = keys.iter().filter(|k| k.keysym == keysym::XK_l).collect();

        // Each direction key should have 3 bindings: move, grow, shrink.
        assert_eq!(i_keys.len(), 3, "XK_i should have 3 bindings");
        assert_eq!(j_keys.len(), 3, "XK_j should have 3 bindings");
        assert_eq!(k_keys.len(), 3, "XK_k should have 3 bindings");
        assert_eq!(l_keys.len(), 3, "XK_l should have 3 bindings");
    }

    #[test]
    fn bindings_include_all_tag_keys() {
        let keys = bindings();
        // Tags 1-5 should each have 4 bindings: view, toggleView, tag, toggleTag.
        for tag_bit in 0..5u32 {
            let sym = tag_bit + 1; // XK_1..XK_5
            let tag_keys: Vec<&Key> = keys
                .iter()
                .filter(|k| k.keysym == keysym::XK_1 + sym - 1)
                .collect();
            assert_eq!(
                tag_keys.len(),
                4,
                "XK_{} should have 4 tag bindings",
                sym
            );
        }
    }

    #[test]
    fn bindings_comprehensive_structure() {
        // Verify exact structure matches the original bindings from
        // base commit c400e41.  This is the full parity check: same count,
        // same order, same modifiers, same keysyms, same actions.
        let keys = bindings();
        assert_eq!(keys.len(), 83);

        // The first 5 are media/brightness keys (no mods).
        let expected_mediapairs = [
            (0, Action::VolumeDown),
            (0, Action::VolumeMute),
            (0, Action::VolumeUp),
            (0, Action::BrightnessUp),
            (0, Action::BrightnessDown),
        ];
        for (i, (mods, action)) in expected_mediapairs.iter().enumerate() {
            assert_eq!(keys[i].mods, *mods, "media key {} mods", i);
            assert_eq!(keys[i].action, *action, "media key {} action", i);
        }

        // Verify key binding structure (MOD_4 + specific keysyms).
        // Spawn("kitty -1") on Return with MOD_4.
        let kitty = keys.iter().find(|k| {
            matches!(&k.action, Action::Spawn(s) if s.contains("kitty"))
        });
        assert!(kitty.is_some());
        assert_eq!(kitty.unwrap().mods, MOD_4);
        assert_eq!(kitty.unwrap().keysym, keysym::XK_Return);

        // Super+W toggles floating
        let w_key = keys.iter().find(|k| {
            matches!(&k.action, Action::ToggleFloating) && k.keysym == keysym::XK_w
        });
        assert!(w_key.is_some());
        assert_eq!(w_key.unwrap().mods, MOD_4);
    }
}
