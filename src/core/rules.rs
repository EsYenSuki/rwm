/// Pure, tested foundation for effective Picom rule semantics.
///
/// Implements the fold semantics from `PICOM_COMPATIBILITY.md` / `CONTRACTS.md`:
/// - ALL matching rules contribute (not first-match-wins).
/// - Later config rules override earlier ones for explicitly-set fields.
/// - Unset/sentinel fields fall through (later rules' values are used).
/// - Animation selection is first-set: the first rule that sets an animation
///   for a given trigger wins; subsequent matching rules cannot override it.

use std::collections::HashMap;

// ── Normalized metadata selectors ────────────────────────────────────────────

/// Window metadata extracted from X11 properties for matching against rules.
/// Only fields used by Picom's `c2_match` are included.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    /// WM_CLASS instance (class_i).
    pub instance: Option<String>,
    /// WM_CLASS class (class_g).
    pub class: Option<String>,
    /// _NET_WM_WINDOW_TYPE or other window_type values.
    pub window_type: Vec<String>,
    /// Whether the window is focused.
    pub focused: bool,
    /// Whether the window is fullscreen.
    pub fullscreen: bool,
    /// Window role (_NET_WM_WINDOW_ROLE).
    pub role: Option<String>,
    /// Geometry match (not yet implemented, placeholder).
    pub geometry: Option<String>,
    /// Client PID.
    pub pid: Option<u32>,
    /// WM_NAME (not window title).
    pub name: Option<String>,
    /// Arbitrary key-value properties.
    pub properties: HashMap<String, String>,
}

/// A single condition (a key = value check against metadata).
/// Supports negation via `negate`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    pub field: String,
    pub value: String,
    pub negate: bool,
}

impl Condition {
    /// Evaluate this condition against `meta`.
    pub fn matches(&self, meta: &Metadata) -> bool {
        let met = match self.field.as_str() {
            "class_i" => meta.instance.as_deref(),
            "class_g" => meta.class.as_deref(),
            "role" => meta.role.as_deref(),
            "name" => meta.name.as_deref(),
            "fullscreen" => Some(if meta.fullscreen { "true" } else { "false" }),
            "focused" => Some(if meta.focused { "true" } else { "false" }),
            _ => meta.properties.get(&self.field).map(|v| v.as_str()),
        };

        let matched = match met {
            Some(v) if self.field == "window_type" => {
                // window_type is a Vec<String> for Picom — we match if value
                // appears in the list. But here we store it as a single field,
                // so the caller should pass a comma-separated list.
                v.split(',').any(|s| s.trim() == self.value)
            }
            Some(v) => *v == self.value,
            None => false,
        };

        if self.negate {
            !matched
        } else {
            matched
        }
    }
}

/// An animation trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trigger {
    Open,
    Close,
    Show,
    Hide,
    Geometry,
    WorkspaceFlyIn,
    WorkspaceFlyOut,
}

/// Per-trigger animation selection.  A `Trigger` can have multiple animation
/// settings; the first matching rule "wins" for each trigger independently.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimationSelection {
    /// For each trigger, the first-set animation options (if any).
    first_set: HashMap<Trigger, EffectOptions>,
}

impl AnimationSelection {
    pub fn get(&self, trigger: Trigger) -> Option<&EffectOptions> {
        self.first_set.get(&trigger)
    }

    /// Attempt to set animation options for a trigger.  Returns `true` if this
    /// was the first set (wins), `false` if already set (loses).
    pub fn set_if_first(&mut self, trigger: Trigger, opts: EffectOptions) -> bool {
        if self.first_set.contains_key(&trigger) {
            false
        } else {
            self.first_set.insert(trigger, opts);
            true
        }
    }

    /// Merge a new rule's animation selection: only unset triggers are filled.
    pub fn merge(&mut self, other: &AnimationSelection) {
        for (trigger, opts) in &other.first_set {
            self.first_set.entry(*trigger).or_insert_with(|| opts.clone());
        }
    }
}

// ── Effect options ───────────────────────────────────────────────────────────

/// Picom-compatible effect options.  Fields that are `None` indicate the rule
/// does not set them (sentinel unknown / fall-through).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EffectOptions {
    /// Shadow opacity (0.0–1.0; None = unset).
    pub shadow_opacity: Option<f32>,
    /// Shadow blur radius (None = unset).
    pub shadow_radius: Option<i32>,
    /// Shadow offset x.
    pub shadow_offset_x: Option<i32>,
    /// Shadow offset y.
    pub shadow_offset_y: Option<i32>,
    /// Window opacity (0.0–1.0; None = unset).
    pub opacity: Option<f32>,
    /// Frame opacity (0.0–1.0; None = unset).
    pub frame_opacity: Option<f32>,
    /// Corner radius (None = unset).
    pub corner_radius: Option<u32>,
    /// Blur method / settings (None = unset).
    pub blur_method: Option<String>,
    /// Blur strength (None = unset).
    pub blur_strength: Option<i32>,
    /// Glass / liquid glass settings (None = unset).
    pub glass_enabled: Option<bool>,
    /// Glass strength for focused windows (None = unset).
    pub glass_strength_focus: Option<i32>,
    /// Glass strength for unfocused windows (None = unset).
    pub glass_strength_unfocus: Option<i32>,
    /// Transition duration in ms (None = unset).
    pub transition_duration: Option<u32>,
    /// Transition curve (cubic bezier: x1, y1, x2, y2).
    pub transition_curve: Option<[f32; 4]>,
}

/// Fold two `EffectOptions` together: `other` overrides `base` for all fields
/// that are explicitly set (not None).  Unset fields in `other` fall through
/// from `base`.
impl EffectOptions {
    pub fn fold(&self, other: &EffectOptions) -> EffectOptions {
        EffectOptions {
            shadow_opacity: other.shadow_opacity.or(self.shadow_opacity),
            shadow_radius: other.shadow_radius.or(self.shadow_radius),
            shadow_offset_x: other.shadow_offset_x.or(self.shadow_offset_x),
            shadow_offset_y: other.shadow_offset_y.or(self.shadow_offset_y),
            opacity: other.opacity.or(self.opacity),
            frame_opacity: other.frame_opacity.or(self.frame_opacity),
            corner_radius: other.corner_radius.or(self.corner_radius),
            blur_method: other.blur_method.clone().or(self.blur_method.clone()),
            blur_strength: other.blur_strength.or(self.blur_strength),
            glass_enabled: other.glass_enabled.or(self.glass_enabled),
            glass_strength_focus: other.glass_strength_focus.or(self.glass_strength_focus),
            glass_strength_unfocus: other.glass_strength_unfocus.or(self.glass_strength_unfocus),
            transition_duration: other.transition_duration.or(self.transition_duration),
            transition_curve: other.transition_curve.or(self.transition_curve),
        }
    }
}

// ── Rule ─────────────────────────────────────────────────────────────────────

/// A single Picom-compatible rule: a list of conditions plus effect options.
/// When ALL conditions match, the rule's effect options contribute to the
/// final fold.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    /// Conditions that ALL must match for this rule to apply.
    pub conditions: Vec<Condition>,
    /// Effect options to merge when this rule matches.
    pub effects: EffectOptions,
    /// Animation effects keyed by trigger (first-set semantics).
    pub animation: AnimationSelection,
}

impl Rule {
    /// Check if all conditions match the given metadata.
    pub fn matches(&self, meta: &Metadata) -> bool {
        self.conditions.iter().all(|c| c.matches(meta))
    }
}

/// Apply a list of rules (in config order, newest-first) to metadata and
/// return the folded result.  Implements:
/// 1. All matching rules contribute (not first-match-wins).
/// 2. Later rules override earlier ones for explicitly-set fields.
/// 3. Animation is first-set per trigger.
pub fn apply_rules(rules: &[Rule], meta: &Metadata) -> EffectOptions {
    let mut folded = EffectOptions::default();
    let mut anim = AnimationSelection::default();

    // Rules are in config order (newest-first from prepend); fold from
    // oldest to newest so that later config rules override earlier ones.
    for rule in rules.iter().rev() {
        if rule.matches(meta) {
            folded = folded.fold(&rule.effects);
            anim.merge(&rule.animation);
        }
    }

    folded
}

/// Check which rules match metadata and return their animation selections.
pub fn collect_matching_animations(rules: &[Rule], meta: &Metadata) -> AnimationSelection {
    let mut anim = AnimationSelection::default();
    for rule in rules.iter().rev() {
        if rule.matches(meta) {
            anim.merge(&rule.animation);
        }
    }
    anim
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta_with_class(instance: &str, class: &str) -> Metadata {
        Metadata {
            instance: Some(instance.to_string()),
            class: Some(class.to_string()),
            ..Default::default()
        }
    }

    fn condition(field: &str, value: &str) -> Condition {
        Condition {
            field: field.to_string(),
            value: value.to_string(),
            negate: false,
        }
    }

    fn condition_neg(field: &str, value: &str) -> Condition {
        Condition {
            field: field.to_string(),
            value: value.to_string(),
            negate: true,
        }
    }

    #[test]
    fn single_rule_applies() {
        let rule = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions {
                shadow_opacity: Some(0.5),
                ..Default::default()
            },
            ..Default::default()
        };
        let meta = meta_with_class("Navigator", "zen");
        assert!(rule.matches(&meta));
        let result = apply_rules(&[rule], &meta);
        assert_eq!(result.shadow_opacity, Some(0.5));
    }

    #[test]
    fn single_rule_does_not_match() {
        let rule = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions {
                shadow_opacity: Some(0.5),
                ..Default::default()
            },
            ..Default::default()
        };
        let meta = meta_with_class("Firefox", "firefox");
        assert!(!rule.matches(&meta));
        let result = apply_rules(&[rule], &meta);
        assert_eq!(result.shadow_opacity, None);
    }

    #[test]
    fn all_matching_rules_fold() {
        // Two rules match; both contribute. Later rule (index 1) overrides
        // shadow_opacity, while index 0's blur_strength falls through.
        let rule1 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions {
                shadow_opacity: Some(0.5),
                blur_strength: Some(3),
                ..Default::default()
            },
            ..Default::default()
        };
        let rule2 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions {
                shadow_opacity: Some(0.8), // overrides
                corner_radius: Some(18),   // adds
                ..Default::default()
            },
            ..Default::default()
        };
        let rules = vec![rule2, rule1]; // newest-first (prepended)
        let meta = meta_with_class("Navigator", "zen");

        let result = apply_rules(&rules, &meta);
        // shadow_opacity is from rule2 (later/newer)
        assert_eq!(result.shadow_opacity, Some(0.8));
        // blur_strength falls through from rule1
        assert_eq!(result.blur_strength, Some(3));
        // corner_radius is from rule2
        assert_eq!(result.corner_radius, Some(18));
    }

    #[test]
    fn sentinel_none_falls_through() {
        // An unset field in a later rule falls through to the earlier value.
        let rule1 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions {
                shadow_opacity: Some(0.3),
                blur_strength: Some(4),
                ..Default::default()
            },
            ..Default::default()
        };
        let rule2 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions {
                // shadow_opacity is None → falls through to rule1's 0.3
                corner_radius: Some(12),
                ..Default::default()
            },
            ..Default::default()
        };
        let rules = vec![rule2, rule1];
        let meta = meta_with_class("Navigator", "zen");
        let result = apply_rules(&rules, &meta);
        assert_eq!(result.shadow_opacity, Some(0.3)); // from rule1
        assert_eq!(result.blur_strength, Some(4)); // from rule1
        assert_eq!(result.corner_radius, Some(12)); // from rule2
    }

    #[test]
    fn later_explicit_fields_override() {
        // When both rules explicitly set the same field, the later one wins.
        let rule1 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions {
                opacity: Some(0.8),
                ..Default::default()
            },
            ..Default::default()
        };
        let rule2 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions {
                opacity: Some(0.5), // explicitly overrides
                ..Default::default()
            },
            ..Default::default()
        };
        let rules = vec![rule2, rule1];
        let meta = meta_with_class("Navigator", "zen");
        let result = apply_rules(&rules, &meta);
        assert_eq!(result.opacity, Some(0.5)); // rule2 is later
    }

    #[test]
    fn first_set_animation_precedence() {
        // Two rules match; the FIRST one to set an animation for a trigger wins.
        // Rules are in config order (newest-first in the list), so the LATER
        // item in the vector was defined first in config, thus wins.
        let rule1 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions::default(),
            animation: {
                let mut a = AnimationSelection::default();
                a.set_if_first(Trigger::Open, EffectOptions {
                    transition_duration: Some(300),
                    transition_curve: Some([0.5, 0.0, 0.5, 1.0]),
                    ..Default::default()
                });
                a
            },
            ..Default::default()
        };
        let rule2 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions::default(),
            animation: {
                let mut a = AnimationSelection::default();
                // Different transition for the same trigger — should be IGNORED
                // because rule1 already set it.
                a.set_if_first(Trigger::Open, EffectOptions {
                    transition_duration: Some(100),
                    ..Default::default()
                });
                a
            },
            ..Default::default()
        };
        let rules = vec![rule2, rule1];
        let meta = meta_with_class("Navigator", "zen");

        let anim = collect_matching_animations(&rules, &meta);
        // rule1 (older config) wins for Open trigger.
        let opts = anim.get(Trigger::Open).unwrap();
        assert_eq!(opts.transition_duration, Some(300));
        assert_eq!(opts.transition_curve, Some([0.5, 0.0, 0.5, 1.0]));
    }

    #[test]
    fn different_triggers_independent() {
        // Each trigger is independent; setting Open doesn't affect Close.
        let rule1 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions::default(),
            animation: {
                let mut a = AnimationSelection::default();
                a.set_if_first(Trigger::Open, EffectOptions {
                    transition_duration: Some(200),
                    ..Default::default()
                });
                a
            },
            ..Default::default()
        };
        let rule2 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions::default(),
            animation: {
                let mut a = AnimationSelection::default();
                a.set_if_first(Trigger::Close, EffectOptions {
                    transition_duration: Some(150),
                    ..Default::default()
                });
                a
            },
            ..Default::default()
        };
        let rules = vec![rule2, rule1];
        let meta = meta_with_class("Navigator", "zen");
        let anim = collect_matching_animations(&rules, &meta);

        assert_eq!(
            anim.get(Trigger::Open).unwrap().transition_duration,
            Some(200)
        );
        assert_eq!(
            anim.get(Trigger::Close).unwrap().transition_duration,
            Some(150)
        );
    }

    #[test]
    fn no_matching_rules_returns_default() {
        let rule = Rule {
            conditions: vec![condition("class_g", "firefox")],
            effects: EffectOptions {
                shadow_opacity: Some(0.5),
                ..Default::default()
            },
            ..Default::default()
        };
        let meta = meta_with_class("Navigator", "zen");
        let result = apply_rules(&[rule], &meta);
        assert_eq!(result, EffectOptions::default());
    }

    #[test]
    fn negated_condition_excludes() {
        let rule = Rule {
            conditions: vec![
                condition("class_g", "zen"),
                condition_neg("fullscreen", "true"),
            ],
            effects: EffectOptions {
                shadow_opacity: Some(0.9),
                ..Default::default()
            },
            ..Default::default()
        };

        // Fullscreen = false → matches (negated condition is satisfied)
        let meta_fullscreen_false = Metadata {
            instance: Some("Navigator".into()),
            class: Some("zen".into()),
            fullscreen: false,
            ..Default::default()
        };
        assert!(rule.matches(&meta_fullscreen_false));

        // Fullscreen = true → does NOT match
        let meta_fullscreen_true = Metadata {
            instance: Some("Navigator".into()),
            class: Some("zen".into()),
            fullscreen: true,
            ..Default::default()
        };
        assert!(!rule.matches(&meta_fullscreen_true));
    }

    #[test]
    fn overlapping_rules_partial_overlap() {
        // Rule 1 applies to "zen" and Rule 2 to "firefox".  Meta matches
        // only Rule 2.
        let rule1 = Rule {
            conditions: vec![condition("class_g", "zen")],
            effects: EffectOptions { shadow_opacity: Some(0.5), ..Default::default() },
            ..Default::default()
        };
        let rule2 = Rule {
            conditions: vec![condition("class_g", "firefox")],
            effects: EffectOptions { shadow_opacity: Some(0.8), ..Default::default() },
            ..Default::default()
        };
        let rules = vec![rule2, rule1];
        let meta = meta_with_class("Firefox", "firefox");
        let result = apply_rules(&rules, &meta);
        assert_eq!(result.shadow_opacity, Some(0.8)); // only rule2 matches
    }

    #[test]
    fn fieldwise_fold_preserves_unset() {
        // Verify that EffectOptions::fold only overrides non-None fields.
        let base = EffectOptions {
            shadow_opacity: Some(0.3),
            blur_strength: Some(4),
            ..Default::default()
        };
        let override_val = EffectOptions {
            shadow_opacity: Some(0.7), // overrides
            corner_radius: Some(10),   // adds
            // blur_strength is None → falls through
            ..Default::default()
        };
        let result = base.fold(&override_val);
        assert_eq!(result.shadow_opacity, Some(0.7));
        assert_eq!(result.blur_strength, Some(4)); // from base
        assert_eq!(result.corner_radius, Some(10)); // from override
    }
}
