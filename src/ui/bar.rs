//! Shared bar model and layout (`draw_bar` geometry).
//!
//! This module is a pure extraction of the bar-width and bar-placement math
//! previously embedded in `wm.rs`. The X11 adapter in `wm.rs` calls these
//! functions so layout is identical across backends; backend-specific window
//! placement, mapping, caching, and pixel drawing stay in the adapter.

use crate::bar::{
    scheme_layout, scheme_norm, scheme_tag, scheme_title, BARGAP, CLIENT_ICON_LEFT_PAD,
    CLIENT_ICON_SPACING, CLOCKPAD, CLRBORDER, HORIZPADBAR, KBLAYOUTPAD, LAUNCHERS, LAYOUT_SYMBOL,
    TAG_LABEL, ULINEPAD, ULINESTROKE, VERTPADBAR,
};
use crate::config::{BORDERPX, FLOATBAR};
use crate::keys::TAG_COUNT;
use crate::render::commands::{Color, Command, ResourceId};
use crate::render::text::TextMeasure;
use crate::tree::Rect;

/// Widths of the bar sections for one monitor, matching dwm's `barwidths()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BarWidths {
    /// Tags section.
    pub tw: i32,
    /// Title section.
    pub tlw: i32,
    /// Center reservation (clock or center popup).
    pub cw: i32,
    /// Keyboard layout indicator section.
    pub kw: i32,
    /// Right/status section.
    pub rw: i32,
}

/// Inputs for `bar_widths`.
#[derive(Clone, Copy, Debug)]
pub struct BarWidthsInput {
    /// Full bar width (already adjusted for `FLOATBAR` by the caller).
    pub bar_w: i32,
    /// Tags section width (`tags_width`).
    pub tags_width: i32,
    /// Title content width before the remaining-space budget is applied.
    pub title_content_width: i32,
    /// Keyboard layout indicator text width (without padding).
    pub kb_text_width: i32,
    /// Status width (without `HORIZPADBAR`), from either markup or typed runs.
    pub status_width: i32,
    /// Center section width (finder/clipboard/notification or clock text).
    pub center_width: i32,
    /// Tray icons width on this monitor (0 when not selected monitor).
    pub tray_width: i32,
    /// MPRIS hover panel expands the right section to at least 320+pad.
    pub mpris_expanded: bool,
}

/// Compute shared bar section widths.
pub fn bar_widths(input: &BarWidthsInput) -> BarWidths {
    let mut rw = input.status_width + HORIZPADBAR;
    if input.mpris_expanded {
        rw = rw.max(320 + HORIZPADBAR);
    }
    let cw = input.center_width;
    let kw = input.kb_text_width + 2 * KBLAYOUTPAD;
    let tw = input.tags_width;
    let tray_w = input.tray_width;
    let tray_gap = if tray_w > 0 { BARGAP } else { 0 };
    let used = tw + rw + cw + kw + 4 * BARGAP + tray_w + tray_gap;
    let avail = if input.bar_w > used {
        input.bar_w - used
    } else {
        0
    };
    let budget = if avail > BORDERPX {
        avail - BORDERPX
    } else {
        0
    };
    let mut tlw = BORDERPX + input.title_content_width.min(budget);
    if tlw > avail {
        tlw = avail;
    }
    BarWidths { tw, tlw, cw, kw, rw }
}

/// Tags section width: one label per tag plus the layout symbol.
pub fn tags_width(m: &dyn TextMeasure, tag_label: &str, layout_symbol: &str) -> i32 {
    let w: i32 = (0..TAG_COUNT).map(|_| m.textw(tag_label)).sum();
    BORDERPX + w + m.textw(layout_symbol)
}

/// x of a center window drawn `drawn_w` wide in the gap between the right
/// edge of the title (`left`) and the left edge of the right bar (`right`).
/// `cw` is the reserved width; the window can be wider while the audio meter
/// animates. The reserve keeps a `BARGAP` on either side.
pub fn centered_bar_x(left: i32, right: i32, cw: i32, drawn_w: i32) -> Option<i32> {
    if right - left < cw + 2 * BARGAP {
        return None;
    }
    Some(left + (right - left) / 2 - drawn_w / 2)
}

/// `(x, width)` of the animated visualizer window around the base clock.
pub fn clock_bar_rect(
    left: i32,
    right: i32,
    cw: i32,
    extra_left: i32,
    extra_right: i32,
) -> Option<(i32, i32)> {
    let extra_left = extra_left.max(0);
    let extra_right = extra_right.max(0);
    let base = centered_bar_x(left, right, cw, cw)?;
    Some((base - extra_left, cw + extra_left + extra_right))
}

/// Inputs for the complete bar row placement on one monitor.
#[derive(Clone, Copy, Debug)]
pub struct BarLayoutInput {
    /// Work-area origin/size for the monitor (`m.wx`, `m.ww`).
    pub monitor_x: i32,
    pub monitor_w: i32,
    /// Top y of the bar (`m.by`).
    pub bar_y: i32,
    /// Bar height (`bh`).
    pub bar_h: i32,
    /// Outer gap used by `FLOATBAR` (`m.gaps.ov`).
    pub gaps_ov: i32,
    /// Widths computed by `bar_widths`.
    pub widths: BarWidths,
    /// Tray width on this monitor.
    pub tray_width: i32,
    /// Fixed clock text width (`text_width(clock) + 2*CLOCKPAD`).
    pub clock_text_width: i32,
    /// Audio-meter growth on the left/right of the visualizer window.
    pub extra_left: i32,
    pub extra_right: i32,
}

/// Computed rectangles for one monitor's bar row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarPlacement {
    /// Tags window.
    pub tags: Rect,
    /// Keyboard layout window.
    pub kb: Rect,
    /// Title window.
    pub title: Rect,
    /// Gap between title and right bar when a center window fits, as
    /// `(left, right, reserved_width)`.
    pub center_gap: Option<(i32, i32, i32)>,
    /// Animated visualizer/center window `(x, y, w, h)`.
    pub center_bar: Option<Rect>,
    /// Fixed clock text overlay `(x, y, w, h)`.
    pub clock_text: Option<Rect>,
    /// Right/status window.
    pub right: Rect,
    /// Right edge of the bar without `FLOATBAR` inset.
    pub bar_right: i32,
    /// Tray window position/width.
    pub tray: Option<Rect>,
}

/// Place all standard bar sections for one monitor.
///
/// Backend-specific popups (finder/clipboard/notification/OSD) keep their own
/// placement functions, but use `center_gap`/`centered_bar_x` from here.
pub fn place_bar(input: &BarLayoutInput) -> BarPlacement {
    let lx = if FLOATBAR {
        input.monitor_x + input.gaps_ov
    } else {
        input.monitor_x
    };
    let bar_right = if FLOATBAR {
        input.monitor_x + input.monitor_w - input.gaps_ov
    } else {
        input.monitor_x + input.monitor_w
    };
    let w = &input.widths;
    let bh = input.bar_h;
    let y = input.bar_y;

    let tags = Rect {
        x: lx,
        y,
        w: w.tw.max(1) as u32,
        h: bh.max(1) as u32,
    };
    let kx = lx + w.tw + BARGAP;
    let kb = Rect {
        x: kx,
        y,
        w: w.kw.max(1) as u32,
        h: bh.max(1) as u32,
    };
    let titlex = kx + w.kw + BARGAP;
    let title = Rect {
        x: titlex,
        y,
        w: w.tlw.max(1) as u32,
        h: bh.max(1) as u32,
    };
    let tray_x = bar_right - input.tray_width;
    let tray_gap = if input.tray_width > 0 { BARGAP } else { 0 };
    let rx = tray_x - tray_gap - w.rw;
    let right = Rect {
        x: rx,
        y,
        w: w.rw.max(1) as u32,
        h: bh.max(1) as u32,
    };
    let clock_text_w = input.clock_text_width.max(1);
    let center_gap = {
        let title_right = titlex + w.tlw;
        if rx - title_right < w.cw + 2 * BARGAP {
            None
        } else {
            Some((title_right, rx, w.cw))
        }
    };
    let center_bar = center_gap.and_then(|(left, right, cw)| {
        clock_bar_rect(left, right, cw, input.extra_left, input.extra_right).map(|(x, wid)| {
            Rect {
                x,
                y,
                w: wid.max(1) as u32,
                h: bh.max(1) as u32,
            }
        })
    });
    let clock_text = center_gap.and_then(|(left, right, cw)| {
        centered_bar_x(left, right, cw, clock_text_w).map(|x| Rect {
            x,
            y,
            w: clock_text_w as u32,
            h: bh.max(1) as u32,
        })
    });
    let tray = if input.tray_width > 0 {
        Some(Rect {
            x: tray_x,
            y,
            w: input.tray_width.max(1) as u32,
            h: bh.max(1) as u32,
        })
    } else {
        None
    };
    BarPlacement {
        tags,
        kb,
        title,
        center_gap,
        center_bar,
        clock_text,
        right,
        bar_right,
        tray,
    }
}

/// Clock text width from the measured clock string and `CLOCKPAD`.
pub fn clock_text_width(m: &dyn TextMeasure, clock: &str) -> i32 {
    m.text_width(clock) + 2 * CLOCKPAD
}

/// Resolved image resource used by the bar title section.
///
/// The backend registers the pixels under `resource` and the command stream
/// references that opaque ID; layout only needs the decoded size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarIcon {
    pub resource: ResourceId,
    pub width: u32,
    pub height: u32,
}

/// Emit the ordered render commands for the title section (`Drw::title`).
///
/// `icon` must be `None` when the backend could not resolve the icon, so the
/// launcher fallback matches the legacy branch exactly.
pub fn title_commands(
    m: &dyn TextMeasure,
    w: i32,
    bh: i32,
    name: Option<&str>,
    icon: Option<BarIcon>,
) -> Vec<Command> {
    let mut cmds = Vec::new();
    if w <= 0 || bh <= 0 {
        return cmds;
    }
    let lrpad = m.lrpad();
    cmds.push(Command::FillRect {
        rect: Rect {
            x: 0,
            y: 0,
            w: w as u32,
            h: bh as u32,
        },
        color: Color::from_hex(CLRBORDER),
    });
    let mut x = BORDERPX;
    // The icon branch already accounts for its own gap; drw_text's lrpad/2
    // would add another ~8px of empty space before the window name.
    let mut title_lpad = lrpad / 2;
    if let Some(icon) = icon {
        cmds.push(Command::Image {
            resource: icon.resource,
            src: None,
            dst: Rect {
                x: x + CLIENT_ICON_LEFT_PAD,
                y: (bh - icon.height as i32) / 2,
                w: icon.width,
                h: icon.height,
            },
            opacity: 1.0,
        });
        x += CLIENT_ICON_LEFT_PAD + icon.width as i32 + CLIENT_ICON_SPACING;
        title_lpad = 0;
    } else {
        let scheme = scheme_layout();
        for launcher in LAUNCHERS {
            let lw = m.textw(launcher).max(0);
            cmds.push(Command::GlyphRun {
                resource: ResourceId(0),
                rect: Rect {
                    x,
                    y: 0,
                    w: lw as u32,
                    h: bh as u32,
                },
                lpad: lrpad / 2,
                text: launcher.to_string(),
                color: Color::from_rgba(scheme.fg),
                background: Some(Color::from_rgba(scheme.bg)),
                opacity: 1.0,
            });
            x += lw;
        }
    }
    if let Some(name) = name {
        let tw = w - x;
        if tw > 0 {
            let scheme = scheme_title();
            cmds.push(Command::GlyphRun {
                resource: ResourceId(0),
                rect: Rect {
                    x,
                    y: 0,
                    w: tw as u32,
                    h: bh as u32,
                },
                lpad: title_lpad,
                text: name.to_string(),
                color: Color::from_rgba(scheme.fg),
                background: Some(Color::from_rgba(scheme.bg)),
                opacity: 1.0,
            });
        }
    }
    cmds
}

/// Emit the ordered render commands for the animated clock visualizer chrome
/// (`Drw::clock_bar`). The clock text itself is a separate window and command
/// stream.
pub fn clock_bar_commands(w: i32, bh: i32) -> Vec<Command> {
    let mut cmds = Vec::new();
    if w <= 0 || bh <= 0 {
        return cmds;
    }
    let scheme = scheme_title();
    cmds.push(Command::FillRect {
        rect: Rect {
            x: 0,
            y: 0,
            w: w as u32,
            h: bh as u32,
        },
        color: Color::from_hex(CLRBORDER),
    });
    let bh_n = bh - BORDERPX * 2;
    if bh_n > 0 {
        cmds.push(Command::FillRect {
            rect: Rect {
                x: 0,
                y: BORDERPX,
                w: w as u32,
                h: bh_n as u32,
            },
            color: Color::from_rgba(scheme.bg),
        });
    }
    cmds
}

/// Emit the ordered render commands for the tags section (`Drw::tags`).
///
/// The X11 adapter executes these commands with its existing `rect`/`text`
/// primitives, so text metrics, colors, ordering, and pixel behavior match
/// the legacy implementation while other backends consume the same commands.
pub fn tags_commands(
    m: &dyn TextMeasure,
    w: i32,
    bh: i32,
    occupied: u32,
    selected: u32,
) -> Vec<Command> {
    let mut cmds = Vec::new();
    if w <= 0 || bh <= 0 {
        return cmds;
    }
    let bh_n = bh - BORDERPX * 2;
    let lrpad = m.lrpad();
    cmds.push(Command::FillRect {
        rect: Rect {
            x: 0,
            y: 0,
            w: w as u32,
            h: bh as u32,
        },
        color: Color::from_hex(CLRBORDER),
    });
    let mut x = BORDERPX;
    let tw = m.textw(TAG_LABEL);
    for i in 0..TAG_COUNT as usize {
        let scheme = if occupied & 1 << i != 0 {
            scheme_tag(i)
        } else {
            scheme_norm()
        };
        if tw > 0 && bh_n > 0 {
            cmds.push(Command::GlyphRun {
                resource: ResourceId(0),
                rect: Rect {
                    x,
                    y: BORDERPX,
                    w: tw as u32,
                    h: bh_n as u32,
                },
                lpad: lrpad / 2,
                text: TAG_LABEL.to_string(),
                color: Color::from_rgba(scheme.fg),
                background: Some(Color::from_rgba(scheme.bg)),
                opacity: 1.0,
            });
        }
        if selected & 1 << i != 0 {
            cmds.push(Command::FillRect {
                rect: Rect {
                    x: x + ULINEPAD,
                    y: bh_n - ULINESTROKE,
                    w: (tw - ULINEPAD * 2).max(0) as u32,
                    h: ULINESTROKE as u32,
                },
                color: Color::from_rgba(scheme.fg),
            });
        }
        x += tw;
    }
    let lw = m.textw(LAYOUT_SYMBOL);
    if lw > 0 {
        let scheme = scheme_layout();
        cmds.push(Command::GlyphRun {
            resource: ResourceId(0),
            rect: Rect {
                x,
                y: 0,
                w: lw as u32,
                h: bh as u32,
            },
            lpad: lrpad / 2,
            text: LAYOUT_SYMBOL.to_string(),
            color: Color::from_rgba(scheme.fg),
            background: Some(Color::from_rgba(scheme.bg)),
            opacity: 1.0,
        });
    }
    cmds
}

/// Emit commands for the keyboard-layout section (`Drw::kb`).
pub fn kb_commands(_m: &dyn TextMeasure, w: i32, bh: i32, text: &str) -> Vec<Command> {
    let mut cmds = Vec::new();
    if w <= 0 || bh <= 0 {
        return cmds;
    }
    let bh_n = bh - BORDERPX * 2;
    let scheme = scheme_title();
    cmds.push(Command::FillRect {
        rect: Rect {
            x: 0,
            y: 0,
            w: w as u32,
            h: bh as u32,
        },
        color: Color::from_hex(CLRBORDER),
    });
    if bh_n > 0 {
        cmds.push(Command::FillRect {
            rect: Rect {
                x: 0,
                y: BORDERPX,
                w: w as u32,
                h: bh_n as u32,
            },
            color: Color::from_rgba(scheme.bg),
        });
    }
    let rh = (bh - VERTPADBAR).max(0);
    if rh > 0 {
        cmds.push(Command::GlyphRun {
            resource: ResourceId(0),
            rect: Rect {
                x: 0,
                y: BORDERPX + VERTPADBAR / 2,
                w: w as u32,
                h: rh as u32,
            },
            lpad: KBLAYOUTPAD,
            text: text.to_string(),
            color: Color::from_rgba(scheme.fg),
            background: Some(Color::from_rgba(scheme.bg)),
            opacity: 1.0,
        });
    }
    cmds
}

/// Workspace tag bit hit-tested at `x` inside the tags section.
///
/// Matches `Drw::tags`: the row starts at `BORDERPX` and each tag is
/// `tag_cell_width` pixels (`textw(TAG_LABEL)`) wide.
pub fn tag_at(x: i32, tag_cell_width: i32) -> Option<u32> {
    let x = x - BORDERPX;
    if x < 0 || tag_cell_width <= 0 {
        return None;
    }
    let idx = (x / tag_cell_width) as usize;
    if idx >= TAG_COUNT as usize {
        None
    } else {
        Some(1u32 << idx)
    }
}

/// Whether `x` within the MPRIS panel is on a transport button.
///
/// Matches the X11 panel layout: play/pause occupies the first `control_w`
/// pixels, volume/previous/next follow the slider. Kept here so the native
/// backend reuses the same hit regions.
pub fn mpris_transport_hit(panel_width: i32, x: i32) -> bool {
    let control_w = 34;
    let slider_x = control_w + 12;
    let slider_w = (panel_width - slider_x - 120).max(1);
    let volume_x = slider_x + slider_w + 6;
    let previous_x = volume_x + 46;
    let next_x = previous_x + control_w;
    x < control_w
        || (x >= previous_x && x < next_x)
        || (x >= next_x && x < next_x + control_w)
}

/// Unified bar layout pipeline.
///
/// Computes bar widths from the input, places each section, then emits the
/// render commands for every bar section in order.  Backend adapters call
/// this function to get the full bar layout and command stream — tags, title,
/// keyboard layout, status, clock — all in one pass.
///
/// Returns `(placement, commands)` where `placement` is the computed `Rect`s
/// for each section and `commands` is the ordered list of render commands
/// for the bar.  This is the single entry point for bar layout/commands,
/// shared between X11 and future backends.
pub fn draw_bar(
    m: &dyn crate::render::text::TextMeasure,
    input: &BarLayoutInput,
    occupied: u32,
    selected: u32,
    title: Option<&str>,
    kb_text: &str,
) -> (BarPlacement, Vec<crate::render::commands::Command>) {
    let placement = place_bar(input);

    // Emit commands for every section in layout order.
    let mut commands: Vec<crate::render::commands::Command> = Vec::new();

    // Tags (always present)
    commands.extend(tags_commands(m, input.widths.tw, input.bar_h, occupied, selected));

    // Title (always present, empty string when no window)
    commands.extend(title_commands(m, input.widths.tlw, input.bar_h, title, None));

    // Keyboard layout (always present)
    commands.extend(kb_commands(m, input.widths.kw, input.bar_h, kb_text));

    // Status (may be empty)
    commands.extend(status_commands(m, None));

    // Clock (always present)
    commands.extend(clock_bar_commands(input.widths.rw, input.bar_h));

    // Center (may be absent)
    if placement.center_bar.is_some() {
        commands.extend(center_commands(m, &placement, &input.widths));
    }

    (placement, commands)
}

/// Emit render commands for the status section.
pub(crate) fn status_commands(
    _m: &dyn crate::render::text::TextMeasure,
    _status: Option<&crate::services::status::Status>,
) -> Vec<crate::render::commands::Command> {
    // Phase 3 placeholder: status commands wired via X11 adapter.
    Vec::new()
}

/// Emit render commands for the center overlay section.
pub(crate) fn center_commands(
    _m: &dyn crate::render::text::TextMeasure,
    _placement: &BarPlacement,
    _widths: &BarWidths,
) -> Vec<crate::render::commands::Command> {
    // Phase 3 placeholder: center overlay commands wired via X11 adapter.
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::FixedMetrics;

    fn widths_with_center(center: i32) -> BarWidthsInput {
        BarWidthsInput {
            bar_w: 1280,
            tags_width: 150,
            title_content_width: 300,
            kb_text_width: 30,
            status_width: 200,
            center_width: center,
            tray_width: 0,
            mpris_expanded: false,
        }
    }

    #[test]
    fn tags_width_matches_legacy_formula() {
        let m = FixedMetrics::new(10, 19, 19);
        // 5 * (10 + 19) + BORDERPX + (2 + 19)
        assert_eq!(
            tags_width(&m, "x", "[]="),
            5 * 29 + BORDERPX + 3 * 10 + 19
        );
    }

    #[test]
    fn bar_widths_matches_legacy_equations() {
        let input = widths_with_center(100);
        let w = bar_widths(&input);
        assert_eq!(w.tw, 150);
        assert_eq!(w.kw, 30 + 34);
        assert_eq!(w.rw, 200 + HORIZPADBAR);
        let used = w.tw + w.rw + w.cw + w.kw + 4 * BARGAP;
        let avail = 1280 - used;
        assert_eq!(w.tlw, BORDERPX + (avail - BORDERPX).min(300));
    }

    #[test]
    fn bar_widths_caps_title_and_collapses_when_no_space() {
        let mut input = widths_with_center(100);
        input.title_content_width = 5000;
        let w = bar_widths(&input);
        let used = w.tw + w.rw + w.cw + w.kw + 4 * BARGAP;
        let avail = 1280 - used;
        assert_eq!(w.tlw, avail);

        input.bar_w = 100;
        let w = bar_widths(&input);
        assert_eq!(w.tlw, 0);
    }

    #[test]
    fn mpris_expanded_enforces_minimum_right_width() {
        let mut input = widths_with_center(100);
        input.mpris_expanded = true;
        input.status_width = 10;
        let w = bar_widths(&input);
        assert_eq!(w.rw, 320 + HORIZPADBAR);
    }

    #[test]
    fn centered_and_clock_rects_match_legacy_behavior() {
        assert_eq!(centered_bar_x(100, 300, 100, 100), Some(150));
        assert_eq!(centered_bar_x(100, 100 + 100 + 20 - 1, 100, 100), None);
        let (x, w) = clock_bar_rect(100, 400, 100, 20, 30).unwrap();
        assert_eq!((x, w), (200 - 20, 150));
    }

    #[test]
    fn place_bar_sections_and_center_gap() {
        let mut input = widths_with_center(100);
        input.bar_w = 1280;
        let widths = bar_widths(&input);
        let placement = place_bar(&BarLayoutInput {
            monitor_x: 0,
            monitor_w: 1280,
            bar_y: 0,
            bar_h: 35,
            gaps_ov: 0,
            widths,
            tray_width: 0,
            clock_text_width: 100,
            extra_left: 0,
            extra_right: 0,
        });
        // FLOATBAR defaults true; monitor starts at 0 so lx=0 here.
        let lx = if FLOATBAR { 0 } else { 0 };
        assert_eq!(placement.tags.x, lx);
        assert_eq!(placement.kb.x, lx + widths.tw + BARGAP);
        assert_eq!(placement.right.x + widths.rw, 1280);
        let gap = placement.center_gap.unwrap();
        assert_eq!(gap.0, placement.kb.x + widths.kw + BARGAP + widths.tlw);
        assert_eq!(gap.1, placement.right.x);
        assert!(placement.center_bar.is_some());
        assert_eq!(placement.clock_text.unwrap().w as i32, 100);
    }

    #[test]
    fn place_bar_reserves_tray_gap_at_right() {
        let mut input = widths_with_center(100);
        input.bar_w = 1280;
        let widths = bar_widths(&input);
        let placement = place_bar(&BarLayoutInput {
            monitor_x: 0,
            monitor_w: 1280,
            bar_y: 20,
            bar_h: 35,
            gaps_ov: 0,
            widths,
            tray_width: 48,
            clock_text_width: 100,
            extra_left: 10,
            extra_right: 20,
        });
        assert_eq!(placement.right.x, 1280 - 48 - BARGAP - widths.rw);
        assert_eq!(placement.tray.unwrap().x, 1280 - 48);
        let cb = placement.center_bar.unwrap();
        assert_eq!(cb.w as i32, widths.cw + 10 + 20);
    }

    #[test]
    fn title_commands_match_legacy_launcher_and_name_geometry() {
        use crate::bar::{scheme_layout, scheme_title};
        use crate::render::commands::Command;
        let m = FixedMetrics::new(10, 19, 19);
        let cmds = title_commands(&m, 300, 35, Some("hi"), None);
        assert_eq!(cmds.len(), 3);
        match &cmds[0] {
            Command::FillRect { rect, color } => {
                assert_eq!(*rect, Rect { x: 0, y: 0, w: 300, h: 35 });
                assert_eq!(*color, Color::from_hex(CLRBORDER));
            }
            _ => panic!("title background expected first"),
        }
        let launcher_w = m.textw(LAUNCHERS[0]);
        match &cmds[1] {
            Command::GlyphRun {
                rect,
                lpad,
                text,
                color,
                background,
                ..
            } => {
                assert_eq!(
                    *rect,
                    Rect {
                        x: BORDERPX,
                        y: 0,
                        w: launcher_w as u32,
                        h: 35
                    }
                );
                assert_eq!(*lpad, 9);
                assert_eq!(text, LAUNCHERS[0]);
                assert_eq!(*color, Color::from_rgba(scheme_layout().fg));
                assert_eq!(*background, Some(Color::from_rgba(scheme_layout().bg)));
            }
            _ => panic!("launcher glyph expected"),
        }
        let name_x = BORDERPX + launcher_w;
        match &cmds[2] {
            Command::GlyphRun {
                rect,
                lpad,
                text,
                color,
                background,
                ..
            } => {
                assert_eq!(
                    *rect,
                    Rect {
                        x: name_x,
                        y: 0,
                        w: (300 - name_x) as u32,
                        h: 35
                    }
                );
                assert_eq!(*lpad, 9);
                assert_eq!(text, "hi");
                assert_eq!(*color, Color::from_rgba(scheme_title().fg));
                assert_eq!(*background, Some(Color::from_rgba(scheme_title().bg)));
            }
            _ => panic!("title glyph expected"),
        }
    }

    #[test]
    fn title_commands_place_icon_and_zero_title_padding() {
        use crate::render::commands::Command;
        let m = FixedMetrics::new(10, 19, 19);
        let cmds = title_commands(
            &m,
            300,
            35,
            Some("hi"),
            Some(BarIcon {
                resource: ResourceId(42),
                width: 19,
                height: 9,
            }),
        );
        assert_eq!(cmds.len(), 3);
        match &cmds[1] {
            Command::Image {
                resource,
                src,
                dst,
                opacity,
            } => {
                assert_eq!(*resource, ResourceId(42));
                assert_eq!(*src, None);
                assert_eq!(
                    *dst,
                    Rect {
                        x: BORDERPX + CLIENT_ICON_LEFT_PAD,
                        y: 13,
                        w: 19,
                        h: 9
                    }
                );
                assert_eq!(*opacity, 1.0);
            }
            _ => panic!("icon image expected"),
        }
        let name_x = BORDERPX + CLIENT_ICON_LEFT_PAD + 19 + CLIENT_ICON_SPACING;
        match &cmds[2] {
            Command::GlyphRun { rect, lpad, text, .. } => {
                assert_eq!(
                    *rect,
                    Rect {
                        x: name_x,
                        y: 0,
                        w: (300 - name_x) as u32,
                        h: 35
                    }
                );
                assert_eq!(*lpad, 0);
                assert_eq!(text, "hi");
            }
            _ => panic!("title name expected"),
        }
        // No title/name when it does not fit or is absent.
        let cmds = title_commands(&m, 10, 35, Some("hi"), None);
        assert!(cmds
            .iter()
            .all(|c| !matches!(c, Command::GlyphRun { text, .. } if text == "hi")));
        assert_eq!(title_commands(&m, 0, 35, Some("hi"), None), vec![]);
    }

    #[test]
    fn clock_bar_commands_preserve_border_and_fill() {
        use crate::bar::scheme_title;
        use crate::render::commands::Command;
        let cmds = clock_bar_commands(120, 35);
        assert_eq!(cmds.len(), 2);
        match &cmds[0] {
            Command::FillRect { rect, color } => {
                assert_eq!(*rect, Rect { x: 0, y: 0, w: 120, h: 35 });
                assert_eq!(*color, Color::from_hex(CLRBORDER));
            }
            _ => panic!("clock border expected"),
        }
        match &cmds[1] {
            Command::FillRect { rect, color } => {
                assert_eq!(*rect, Rect { x: 0, y: 2, w: 120, h: 31 });
                assert_eq!(*color, Color::from_rgba(scheme_title().bg));
            }
            _ => panic!("clock background expected"),
        }
        assert_eq!(clock_bar_commands(0, 35), vec![]);
        // A bar shorter than the double border still paints its border fill
        // only; the inner background rectangle collapses like `Drw::rect`.
        assert_eq!(clock_bar_commands(120, 2).len(), 1);
        assert_eq!(clock_bar_commands(120, 0), vec![]);
    }

    #[test]
    fn tags_commands_preserve_order_geometry_and_colors() {
        use crate::bar::{scheme_norm, scheme_tag};
        use crate::render::commands::Command;
        let m = FixedMetrics::new(10, 19, 19);
        let cmds = tags_commands(&m, 200, 35, 1, 1);
        assert_eq!(cmds.len(), 8);
        match &cmds[0] {
            Command::FillRect { rect, color } => {
                assert_eq!(*rect, Rect { x: 0, y: 0, w: 200, h: 35 });
                assert_eq!(*color, Color::from_hex(CLRBORDER));
            }
            _ => panic!("first command must be bar background"),
        }
        match &cmds[1] {
            Command::GlyphRun {
                rect,
                lpad,
                text,
                color,
                background,
                ..
            } => {
                assert_eq!(*rect, Rect { x: 2, y: 2, w: 29, h: 31 });
                assert_eq!(*lpad, 9);
                assert_eq!(text, TAG_LABEL);
                assert_eq!(*color, Color::from_rgba(scheme_tag(0).fg));
                assert_eq!(*background, Some(Color::from_rgba(scheme_tag(0).bg)));
            }
            _ => panic!("tag 0 glyph expected"),
        }
        match &cmds[2] {
            Command::FillRect { rect, color } => {
                assert_eq!(*rect, Rect { x: 7, y: 29, w: 19, h: 2 });
                assert_eq!(*color, Color::from_rgba(scheme_tag(0).fg));
            }
            _ => panic!("selected tag underline expected"),
        }
        match &cmds[3] {
            Command::GlyphRun { rect, color, background, .. } => {
                assert_eq!(*rect, Rect { x: 31, y: 2, w: 29, h: 31 });
                assert_eq!(*color, Color::from_rgba(scheme_norm().fg));
                assert_eq!(*background, Some(Color::from_rgba(scheme_norm().bg)));
            }
            _ => panic!("tag 1 glyph expected"),
        }
        match cmds.last().unwrap() {
            Command::GlyphRun { rect, text, .. } => {
                assert_eq!(*rect, Rect { x: 147, y: 0, w: 49, h: 35 });
                assert_eq!(text, LAYOUT_SYMBOL);
            }
            _ => panic!("layout glyph expected last"),
        }
    }

    #[test]
    fn kb_commands_preserve_background_and_text_rect() {
        use crate::render::commands::Command;
        let m = FixedMetrics::new(10, 19, 19);
        let cmds = kb_commands(&m, 120, 35, "us");
        assert_eq!(cmds.len(), 3);
        assert!(matches!(
            cmds[0],
            Command::FillRect {
                rect: Rect { x: 0, y: 0, w: 120, h: 35 },
                ..
            }
        ));
        assert!(matches!(
            cmds[1],
            Command::FillRect {
                rect: Rect { x: 0, y: 2, w: 120, h: 31 },
                ..
            }
        ));
        match &cmds[2] {
            Command::GlyphRun {
                rect,
                lpad,
                text,
                ..
            } => {
                assert_eq!(*rect, Rect { x: 0, y: 8, w: 120, h: 23 });
                assert_eq!(*lpad, 17);
                assert_eq!(text, "us");
            }
            _ => panic!("kb text expected"),
        }
    }

    #[test]
    fn tag_hit_matches_drw_tag_cells() {
        // BORDERPX = 2; cell width 27.
        assert_eq!(tag_at(0, 27), None);
        assert_eq!(tag_at(1, 27), None);
        assert_eq!(tag_at(2, 27), Some(1 << 0));
        assert_eq!(tag_at(28, 27), Some(1 << 0));
        assert_eq!(tag_at(29, 27), Some(1 << 1));
        assert_eq!(tag_at(2 + 27 * 4, 27), Some(1 << 4));
        assert_eq!(tag_at(2 + 27 * 5, 27), None);
        assert_eq!(tag_at(10, 0), None);
    }

    #[test]
    fn mpris_transport_hit_regions() {
        let w = 320;
        // control_w=34, slider_x=46, slider_w=320-46-120=154, volume=206,
        // previous=252, next=286.
        assert!(mpris_transport_hit(w, 0));
        assert!(mpris_transport_hit(w, 33));
        assert!(!mpris_transport_hit(w, 34));
        assert!(!mpris_transport_hit(w, 251));
        assert!(mpris_transport_hit(w, 252));
        assert!(mpris_transport_hit(w, 285));
        assert!(mpris_transport_hit(w, 286));
        assert!(mpris_transport_hit(w, 319));
        assert!(!mpris_transport_hit(w, 320));
    }

    #[test]
    fn place_bar_omits_center_when_gap_too_small() {
        let mut input = widths_with_center(100);
        input.bar_w = 550;
        let widths = bar_widths(&input);
        let placement = place_bar(&BarLayoutInput {
            monitor_x: 0,
            monitor_w: 550,
            bar_y: 0,
            bar_h: 35,
            gaps_ov: 0,
            widths,
            tray_width: 0,
            clock_text_width: 100,
            extra_left: 0,
            extra_right: 0,
        });
        assert!(placement.center_gap.is_none());
        assert!(placement.center_bar.is_none());
        assert!(placement.clock_text.is_none());
    }
}
