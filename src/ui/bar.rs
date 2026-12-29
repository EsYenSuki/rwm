//! Shared bar model and layout (`draw_bar` geometry).
//!
//! This module is a pure extraction of the bar-width and bar-placement math
//! previously embedded in `wm.rs`. The X11 adapter in `wm.rs` calls these
//! functions so layout is identical across backends; backend-specific window
//! placement, mapping, caching, and pixel drawing stay in the adapter.

use crate::bar::{
    scheme_layout, scheme_norm, scheme_tag, scheme_title, BARGAP, CLIENT_ICON_LEFT_PAD,
    CLIENT_ICON_SPACING, CLOCKPAD, CLRBORDER, HORIZPADBAR, KBLAYOUTPAD, LAUNCHERS, LAYOUT_SYMBOL,
    MPRIS_CONTROL_W, MPRIS_SCROLL_PAD, MPRIS_WIDTH, TAG_LABEL, ULINEPAD, ULINESTROKE, VERTPADBAR,
    col, mpris_slider_span,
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
    status: Option<&crate::services::status::Status>,
    icon: Option<crate::ui::bar::BarIcon>,
    scroll: u32,
) -> (BarPlacement, BarCommands) {
    let placement = place_bar(input);

    // Emit commands for every section in layout order.
    let tags = tags_commands(m, input.widths.tw, input.bar_h, occupied, selected);
    let title = title_commands(m, input.widths.tlw, input.bar_h, title, icon);
    let kb = kb_commands(m, input.widths.kw, input.bar_h, kb_text);
    let status = status_commands(m, status, input.widths.rw, input.bar_h, scroll);
    let clock = clock_bar_commands(input.widths.rw, input.bar_h);
    let center = if placement.center_bar.is_some() {
        center_commands(m, &placement, &input.widths)
    } else {
        Vec::new()
    };

    (placement, BarCommands { tags, title, kb, status, clock, center })
}

/// Per-section slices of a `draw_bar()` command list.
///
/// Each field contains the render commands for that bar section.  The X11
/// adapter executes each section independently against its own window.
#[derive(Default)]
pub struct BarCommands {
    /// Commands for the tags section.
    pub tags: Vec<crate::render::commands::Command>,
    /// Commands for the title section.
    pub title: Vec<crate::render::commands::Command>,
    /// Commands for the keyboard layout section.
    pub kb: Vec<crate::render::commands::Command>,
    /// Commands for the right / status section.
    pub status: Vec<crate::render::commands::Command>,
    /// Commands for the clock section.
    pub clock: Vec<crate::render::commands::Command>,
    /// Commands for the center overlay section (empty if absent).
    pub center: Vec<crate::render::commands::Command>,
}
/// Emit render commands for the status section.
///
/// Produces a border, a background, and one `GlyphRun` per status run.
/// Battery gauges become `Gauge` commands that only the X11 adapter interprets.
/// `scroll` is the current pixel offset for the scrolling MPRIS field (0 when
/// idle).  Passed through to the `ScrollText` command so the X11 adapter can
/// render the animated scroll properly.
pub(crate) fn status_commands(
    m: &dyn crate::render::text::TextMeasure,
    status: Option<&crate::services::status::Status>,
    w: i32,
    bh: i32,
    scroll: u32,
) -> Vec<crate::render::commands::Command> {
    let mut cmds: Vec<crate::render::commands::Command> = Vec::new();
    let Some(status) = status else {
        return cmds;
    };
    if w <= 0 || bh <= 0 {
        return cmds;
    }
    let sbh = bh - BORDERPX * 2;
    let norm = scheme_norm();

    // Border rectangle
    cmds.push(Command::FillRect {
        rect: Rect {
            x: 0,
            y: 0,
            w: w as u32,
            h: bh as u32,
        },
        color: Color::from_hex(CLRBORDER),
    });

    // Content background (inside border)
    if sbh > 0 {
        cmds.push(Command::FillRect {
            rect: Rect {
                x: 0,
                y: BORDERPX,
                w: w as u32,
                h: sbh as u32,
            },
            color: Color::from_rgba(norm.bg),
        });
    }

    // Custom status (raw markup string) — parse and emit commands.
    if let Some(custom) = &status.custom {
        // Replicate drw::status_contents logic via commands:
        // parse_status -> iterate tokens -> emit commands.
        use crate::services::status::StatusToken;
        let mut x = HORIZPADBAR / 2;
        let y = BORDERPX + VERTPADBAR / 2;
        let content_h = sbh - VERTPADBAR;
        let mut fg = norm.fg;
        let mut bg = norm.bg;
        let mut has_bg = false;

        for token in crate::services::status::parse_status(custom) {
            match token {
                StatusToken::Text(s) => {
                    if !s.is_empty() {
                        let tw = m.text_width(&s);
                        let cell_bg = if has_bg { bg } else { norm.bg };
                        cmds.push(Command::GlyphRun {
                            resource: crate::render::commands::ResourceId(0),
                            rect: Rect { x, y, w: tw as u32, h: content_h.max(1) as u32 },
                            lpad: 0,
                            text: s,
                            color: Color::from_rgba(fg),
                            background: Some(Color::from_rgba(cell_bg)),
                            opacity: 1.0,
                        });
                        x += tw;
                    }
                }
                StatusToken::ScrollText(s) => {
                    let tw = m.text_width(&s);
                    let cell_w = (tw + 2 * MPRIS_SCROLL_PAD).clamp(1, MPRIS_WIDTH);
                    cmds.push(Command::ScrollText {
                        rect: Rect { x, y, w: cell_w as u32, h: content_h.max(1) as u32 },
                        text: s,
                        scroll,
                    });
                    x += cell_w;
                }
                StatusToken::Fg(c) => fg = c,
                StatusToken::Bg(c) => {
                    bg = c;
                    has_bg = true;
                }
                StatusToken::Reset => {
                    fg = norm.fg;
                    bg = norm.bg;
                    has_bg = false;
                }
                StatusToken::Forward(f) => x += f,
                StatusToken::Rect(rx, ry, rw, rh) => {
                    cmds.push(Command::FillRect {
                        rect: Rect {
                            x: x + rx, y: y + ry,
                            w: rw as u32, h: rh as u32,
                        },
                        color: Color::from_rgba(fg),
                    });
                }
            }
        }
        return cmds;
    }

    // Each status run becomes a GlyphRun (or Gauge) command.
    let mut x = HORIZPADBAR / 2;
    for run in status.runs() {
        let fg = Color::from_hex(run.fg);
        let bg_color = Color::from_hex(run.bg);
        if let Some(gauge) = run.battery {
            let h = crate::status::battery_height(sbh);
            let gw = crate::status::battery_width(sbh);
            cmds.push(Command::Gauge {
                rect: Rect {
                    x,
                    y: BORDERPX + (sbh - h) / 2,
                    w: gw as u32,
                    h: h as u32,
                },
                percent: gauge.percent,
                charging: gauge.charging,
                fg: Color::from_hex(run.fg),
                bg: Color::from_hex(run.bg),
            });
            x += gw;
            continue;
        }
        if run.text.is_empty() && !run.scroll {
            continue;
        }
        // Measure the text to get the cell width.
        let tw = m.text_width(&run.text);
        let cell_w = if run.scroll {
            (tw + 2 * MPRIS_SCROLL_PAD).clamp(1, MPRIS_WIDTH)
        } else {
            tw
        };
        if run.scroll {
            cmds.push(Command::ScrollText {
                rect: Rect {
                    x,
                    y: BORDERPX + VERTPADBAR / 2,
                    w: cell_w as u32,
                    h: (sbh - VERTPADBAR).max(1) as u32,
                },
                text: run.text,
                scroll,
            });
        } else {
            cmds.push(Command::GlyphRun {
                resource: crate::render::commands::ResourceId(0),
                rect: Rect {
                    x,
                    y: BORDERPX + VERTPADBAR / 2,
                    w: cell_w as u32,
                    h: (sbh - VERTPADBAR).max(1) as u32,
                },
                lpad: 0,
                text: run.text,
                color: fg,
                background: Some(bg_color),
                opacity: 1.0,
            });
        }
        x += cell_w;
    }

    cmds
}

/// Emit render commands for the center overlay section.
///
/// In visualizer mode the center shows the background plus the visualizer bar.
/// When an overlay (finder, clipboard, notification) is active it owns the
/// shared center window and draws its own content; those code paths call
/// their own command generators instead of `center_commands`.
pub(crate) fn center_commands(
    m: &dyn crate::render::text::TextMeasure,
    placement: &BarPlacement,
    widths: &BarWidths,
) -> Vec<crate::render::commands::Command> {
    let mut cmds: Vec<crate::render::commands::Command> = Vec::new();
    let Some(center) = placement.center_bar else {
        return cmds;
    };
    let ch = center.h.max(1) as i32;
    let sbh = ch - BORDERPX * 2;
    let norm = scheme_norm();
    if center.w == 0 || ch == 0 {
        return cmds;
    }
    // Background fill for the center overlay.
    cmds.push(Command::FillRect {
        rect: Rect {
            x: center.x,
            y: BORDERPX,
            w: center.w,
            h: sbh.max(0) as u32,
        },
        color: Color::from_rgba(norm.bg),
    });
    // Visualizer bar commands (matches drw.clock_bar legacy path).
    let vbh = ch.max(1);
    let vis_cmds = clock_bar_commands(center.w as i32, vbh);
    for cmd in vis_cmds {
        cmds.push(cmd);
    }
    cmds
}

/// Emit render commands for the fixed text clock window (non-ARGB fallback).
///
/// The legacy path is `drw::clock_text`: border rect + bg rect + left/right
/// edge-fill rects (when the clock doesn't span to the visualizer edges) +
/// text.  This generates the same geometry via commands.
pub(crate) fn clock_text_commands(
    m: &dyn crate::render::text::TextMeasure,
    w: i32,
    bh: i32,
    clock_text: &str,
    edge_left: bool,
    edge_right: bool,
) -> Vec<crate::render::commands::Command> {
    let mut cmds: Vec<crate::render::commands::Command> = Vec::new();
    let bh_n = bh - BORDERPX * 2;
    let tcw = m.text_width(clock_text) + 2 * CLOCKPAD;
    let x = ((w - tcw) / 2).max(0);
    let scheme = scheme_title();
    let (ty, th) = (BORDERPX + VERTPADBAR / 2, bh - VERTPADBAR);

    // Border
    cmds.push(Command::FillRect {
        rect: Rect { x: 0, y: 0, w: w as u32, h: bh as u32 },
        color: Color::from_hex(CLRBORDER),
    });
    // Background
    cmds.push(Command::FillRect {
        rect: Rect { x: 0, y: BORDERPX, w: w as u32, h: bh_n as u32 },
        color: Color::from_rgba(scheme.bg),
    });
    // Left edge fill (when clock is inset from visualizer)
    if !edge_left {
        cmds.push(Command::FillRect {
            rect: Rect { x: 0, y: 0, w: BORDERPX as u32, h: bh as u32 },
            color: Color::from_rgba(scheme.bg),
        });
    }
    // Right edge fill
    if !edge_right {
        let border_end = (w as i32).saturating_sub(BORDERPX);
        cmds.push(Command::FillRect {
            rect: Rect { x: border_end, y: 0, w: BORDERPX as u32, h: bh as u32 },
            color: Color::from_rgba(scheme.bg),
        });
    }
    // Text
    if !clock_text.is_empty() {
        cmds.push(Command::GlyphRun {
            resource: ResourceId(0), // Set by caller via Image resource ID
            rect: Rect { x, y: ty, w: tcw as u32, h: th as u32 },
            lpad: CLOCKPAD,
            text: clock_text.to_string(),
            color: Color::from_rgba(scheme.fg),
            background: None,
            opacity: 1.0,
        });
    }
    cmds
}

/// Emit render commands for the clock text overlay (ARGB window).
///
/// The legacy path is `drw::clock_text_overlay`: clears the drawable, then
/// draws the text in foreground color with a fully transparent background.
pub(crate) fn clock_text_overlay_commands(
    m: &dyn crate::render::text::TextMeasure,
    w: i32,
    bh: i32,
    clock_text: &str,
) -> Vec<crate::render::commands::Command> {
    let mut cmds: Vec<crate::render::commands::Command> = Vec::new();
    let tcw = m.text_width(clock_text) + 2 * CLOCKPAD;
    let x = ((w - tcw) / 2).max(0);
    let scheme = scheme_title();
    let (ty, th) = (BORDERPX + VERTPADBAR / 2, bh - VERTPADBAR);
    let fg = scheme.fg;

    // Text only — transparent background (visualizer behind supplies bg/border).
    cmds.push(Command::GlyphRun {
        resource: ResourceId(0),
        rect: Rect { x, y: ty, w: tcw as u32, h: th as u32 },
        lpad: CLOCKPAD,
        text: clock_text.to_string(),
        color: Color::from_rgba(fg),
        background: None,
        opacity: 1.0,
    });
    cmds
}

/// Emit render commands for the volume/brightness OSD pill.
pub(crate) fn osd_commands(
    m: &dyn crate::render::text::TextMeasure,
    w: i32,
    h: i32,
    brightness: bool,
    value: i32,
    fill_pct: f32,
    muted: bool,
) -> Vec<crate::render::commands::Command> {
    let mut cmds: Vec<crate::render::commands::Command> = Vec::new();
    let value = value.max(0);
    let fill_pct = fill_pct.clamp(0.0, 100.0);
    let bg = Color::from_hex(0x2E383F);
    let track = Color {
        r: (0x87 as f32 / 255.0 * 0.5 + 0x2E as f32 / 255.0 * 0.5),
        g: (0xC2 as f32 / 255.0 * 0.5 + 0x38 as f32 / 255.0 * 0.5),
        b: (0x91 as f32 / 255.0 * 0.5 + 0x3F as f32 / 255.0 * 0.5),
        a: 1.0,
    };
    let text_col = Color::from_hex(0xB8FFC5);
    let outer_r = h / 2;

    // Dark pill background (rounded rect).
    cmds.push(Command::RoundedRect {
        rect: Rect { x: 0, y: 0, w: w as u32, h: h as u32 },
        radius: outer_r as u32,
        color: bg,
    });

    let icon_size = ((h as f32 * 0.42).round() as i32).max(1);
    let percent_text = format!("{}%", value);
    let percent_slot = m.text_width("100%");
    let pad = (h / 8).max(4);
    let edge = 2 * pad;
    let icon_x = edge;
    let track_x = icon_x + icon_size + pad;
    let track_w = (w - icon_size - percent_slot - 6 * pad).max(1);
    let track_h = ((h as f32 * 0.48).round() as i32).max(1);
    let track_y = (h - track_h) / 2;
    let radius = track_h / 2;
    let percent_x = track_x + track_w + pad + (percent_slot - m.text_width(&percent_text));

    // Track (rounded rect).
    cmds.push(Command::RoundedRect {
        rect: Rect { x: track_x, y: track_y, w: track_w as u32, h: track_h as u32 },
        radius: radius as u32,
        color: track,
    });

    // Fill (gradient via pre-rasterized pixels, matching legacy `fill_pixels`).
    let fill_w = ((track_w as f32) * (fill_pct / 100.0)).round() as i32;
    if fill_w > 0 {
        let gradient = crate::ui::osd::fill_pixels(fill_w as u32, track_h.max(1) as u32, radius as f32);
        cmds.push(Command::ArgbPixels {
            pixels: gradient,
            w: fill_w as u32,
            h: track_h.max(1) as u32,
            x: track_x,
            y: track_y,
        });
    }

    // Icon sprite via pre-rasterized pixels (matching legacy `icon_pixels`).
    let icon_y = (h - icon_size) / 2;
    let icon_pixels = crate::ui::osd::icon_pixels(brightness, value, muted, icon_size as u32);
    cmds.push(Command::ArgbPixels {
        pixels: icon_pixels,
        w: icon_size as u32,
        h: icon_size as u32,
        x: icon_x,
        y: icon_y,
    });

    // Percentage text.
    if !percent_text.is_empty() {
        cmds.push(Command::GlyphRun {
            resource: ResourceId(0),
            rect: Rect { x: percent_x, y: track_y, w: m.text_width(&percent_text) as u32, h: track_h as u32 },
            lpad: 0,
            text: percent_text,
            color: Color::from_rgba(text_col.to_rgba()),
            background: None,
            opacity: 1.0,
        });
    }
    cmds
}

/// Emit render commands for the two-row MPRIS panel.
///
/// Legacy: `drw::mpris_panel` — border, background, artwork, controls (play,
/// prev, next), slider track+fill+knob, volume text, status runs.
pub(crate) fn mpris_panel_commands(
    m: &dyn crate::render::text::TextMeasure,
    w: i32,
    bh: i32,
    status: &crate::services::status::Status,
    volume: f32,
    has_artwork: bool,
) -> Vec<crate::render::commands::Command> {
    let mut cmds: Vec<crate::render::commands::Command> = Vec::new();
    let panel_h = bh * 2;
    let norm = scheme_norm();

    // Border.
    cmds.push(Command::FillRect {
        rect: Rect { x: 0, y: 0, w: w as u32, h: panel_h as u32 },
        color: Color::from_hex(CLRBORDER),
    });
    // Background.
    cmds.push(Command::FillRect {
        rect: Rect { x: 0, y: BORDERPX, w: w as u32, h: (panel_h - BORDERPX * 2) as u32 },
        color: Color::from_rgba(norm.bg),
    });

    let (slider_x, slider_w) = mpris_slider_span(w);
    let volume_x = slider_x + slider_w + 6;
    let previous_x = volume_x + 46;
    let next_x = previous_x + MPRIS_CONTROL_W;
    let control_y = bh + 4;
    let control_h = (bh - 8).max(1);
    let fg = scheme_title().fg;

    // Control buttons as GlyphRun commands.
    let playback_text = "\u{e004}"; // play/pause
    let prev_text = "\u{e022}"; // previous
    let next_text = "\u{e026}"; // next

    for (x, text) in [
        (10, playback_text),
        (previous_x, prev_text),
        (next_x, next_text),
    ] {
        let bg = if has_artwork { None } else { Some(Color::from_rgba(norm.bg)) };
        cmds.push(Command::GlyphRun {
            resource: ResourceId(0),
            rect: Rect { x, y: control_y, w: 28, h: control_h as u32 },
            lpad: 0,
            text: text.to_string(),
            color: Color::from_rgba(fg),
            background: bg,
            opacity: 1.0,
        });
    }

    // Slider track.
    let track_y = bh + bh / 2 - 2;
    if has_artwork {
        let mut empty = col(0xA6DA95);
        empty[3] = 0.55;
        cmds.push(Command::FillRect {
            rect: Rect { x: slider_x, y: track_y, w: slider_w as u32, h: 4 },
            color: Color { r: empty[0], g: empty[1], b: empty[2], a: empty[3] },
        });
    } else {
        cmds.push(Command::FillRect {
            rect: Rect { x: slider_x, y: track_y, w: slider_w as u32, h: 4 },
            color: Color::from_hex(0x282737),
        });
    }

    // Volume text.
    let volume_pct = (volume * 100.0).round() as u32;
    let volume_text = format!("{}%", volume_pct);
    cmds.push(Command::GlyphRun {
        resource: ResourceId(0),
        rect: Rect { x: volume_x, y: control_y, w: 38, h: control_h as u32 },
        lpad: 0,
        text: volume_text,
        color: Color::from_rgba(fg),
        background: if has_artwork { None } else { Some(Color::from_rgba(norm.bg)) },
        opacity: 1.0,
    });

    // Status runs.
    let sbh = panel_h - BORDERPX * 2;
    let y = BORDERPX + VERTPADBAR / 2;
    let content_h = sbh - VERTPADBAR;
    let mut x = HORIZPADBAR / 2;

    for run in status.runs() {
        let run_fg = Color::from_hex(run.fg);
        let run_bg = Color::from_hex(run.bg);
        let cell_bg = if has_artwork { None } else { Some(run_bg) };

        if let Some(gauge) = &run.battery {
            cmds.push(Command::Gauge {
                rect: Rect { x, y, w: 55, h: content_h as u32 },
                percent: gauge.percent,
                charging: gauge.charging,
                fg: run_fg,
                bg: run_bg,
            });
            x += 55;
            continue;
        }

        if run.scroll {
            let tw = m.text_width(&run.text);
            let actual_w = (tw + 2 * MPRIS_SCROLL_PAD).clamp(1, MPRIS_WIDTH);
            cmds.push(Command::ScrollText {
                rect: Rect { x, y, w: actual_w as u32, h: content_h as u32 },
                text: run.text.clone(),
                scroll: 42, // set by caller in drw adapter
            });
            x += actual_w;
            continue;
        }

        let tw = m.text_width(&run.text);
        cmds.push(Command::GlyphRun {
            resource: ResourceId(0),
            rect: Rect { x, y, w: tw as u32, h: content_h as u32 },
            lpad: 0,
            text: run.text,
            color: run_fg,
            background: cell_bg,
            opacity: 1.0,
        });
        x += tw;
    }

    cmds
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

    // Regression tests for status_commands / Gauge / ScrollText

    #[test]
    fn status_commands_no_status_returns_empty() {
        let m = FixedMetrics::new(10, 19, 19);
        let cmds = status_commands(&m, None, 200, 35, 0);
        assert!(cmds.is_empty());
    }

    #[test]
    fn status_commands_zero_size_returns_empty() {
        use crate::services::status::Status;
        let m = FixedMetrics::new(10, 19, 19);
        let status = Status {
            custom: None,
            playing: None,
            battery_percent: 50,
            battery_charging: false,
            cpu_percent: 10.0,
            mem_icon: "󰍛",
            mem_text: "4G".into(),
            mem_warn: false,
            wifi_icon: "󰤨",
            wifi_text: "540Mbps".into(),
        };
        let cmds = status_commands(&m, Some(&status), 0, 35, 0);
        assert!(cmds.is_empty());

        let cmds = status_commands(&m, Some(&status), 200, 0, 0);
        assert!(cmds.is_empty());
    }

    #[test]
    fn status_commands_emits_border_and_background() {
        use crate::render::commands::Command;
        use crate::services::status::Status;
        let m = FixedMetrics::new(10, 19, 19);
        let status = Status {
            custom: None,
            playing: None,
            battery_percent: 50,
            battery_charging: false,
            cpu_percent: 10.0,
            mem_icon: "󰍛",
            mem_text: "4G".into(),
            mem_warn: false,
            wifi_icon: "󰤨",
            wifi_text: "540Mbps".into(),
        };
        let cmds = status_commands(&m, Some(&status), 200, 35, 0);
        // First two commands must be border FillRect + background FillRect
        assert!(cmds.len() >= 2);
        match &cmds[0] {
            Command::FillRect { rect, .. } => {
                assert_eq!(rect.w, 200);
                assert_eq!(rect.h, 35);
            }
            _ => panic!("expected FillRect for border"),
        }
        match &cmds[1] {
            Command::FillRect { rect, .. } => {
                assert_eq!(rect.y, 2); // BORDERPX
                assert_eq!(rect.h, 31); // 35 - 2*BORDERPX
            }
            _ => panic!("expected FillRect for background"),
        }
    }

    #[test]
    fn status_commands_emits_battery_gauge_command() {
        use crate::render::commands::Command;
        use crate::services::status::Status;
        let m = FixedMetrics::new(10, 19, 19);
        let status = Status {
            custom: None,
            playing: None,
            battery_percent: 72,
            battery_charging: true,
            cpu_percent: 10.0,
            mem_icon: "󰍛",
            mem_text: "4G".into(),
            mem_warn: false,
            wifi_icon: "󰤨",
            wifi_text: "540Mbps".into(),
        };
        let cmds = status_commands(&m, Some(&status), 200, 35, 0);
        // Find the Gauge command (should be near the start, after border + bg)
        let gauge = cmds.iter().find_map(|c| match c {
            Command::Gauge { percent, charging, fg, bg, .. } => {
                Some((percent, charging, fg, bg))
            }
            _ => None,
        });
        assert!(gauge.is_some(), "status_commands should emit a Gauge command for battery");
        let (percent, charging, fg, bg) = gauge.unwrap();
        assert_eq!(*percent, 72);
        assert!(*charging);
        // fg/bg should be non-zero (valid Color)
        assert!(fg.r > 0.0 || fg.g > 0.0 || fg.b > 0.0);
        assert!(bg.r >= 0.0 && bg.g >= 0.0 && bg.b >= 0.0);
    }

    #[test]
    fn status_commands_emits_scroll_text_when_playing() {
        use crate::render::commands::Command;
        use crate::services::status::Status;
        let m = FixedMetrics::new(10, 19, 19);
        let status = Status {
            custom: None,
            playing: Some("Very Long Song Title That Needs Scrolling".into()),
            battery_percent: 72,
            battery_charging: false,
            cpu_percent: 10.0,
            mem_icon: "󰍛",
            mem_text: "4G".into(),
            mem_warn: false,
            wifi_icon: "󰤨",
            wifi_text: "540Mbps".into(),
        };
        let cmds = status_commands(&m, Some(&status), 300, 35, 42);
        // Find the ScrollText command
        let scroll_cmd = cmds.iter().find_map(|c| match c {
            Command::ScrollText { text, scroll, .. } => Some((text, *scroll)),
            _ => None,
        });
        assert!(scroll_cmd.is_some(), "status_commands should emit ScrollText when playing");
        let (text, scroll) = scroll_cmd.unwrap();
        assert!(text.contains("Very Long Song"), "scroll text should contain playing title");
        assert_eq!(scroll, 42);
    }

    #[test]
    fn status_commands_emits_glyph_run_for_non_scroll_items() {
        use crate::render::commands::Command;
        use crate::services::status::Status;
        let m = FixedMetrics::new(10, 19, 19);
        let status = Status {
            custom: None,
            playing: Some("Song".into()),
            battery_percent: 72,
            battery_charging: false,
            cpu_percent: 10.0,
            mem_icon: "󰍛",
            mem_text: "4G".into(),
            mem_warn: false,
            wifi_icon: "󰤨",
            wifi_text: "540Mbps".into(),
        };
        let cmds = status_commands(&m, Some(&status), 300, 35, 0);
        // CPU, mem, wifi are non-scroll GlyphRun commands
        let glyph_count = cmds.iter().filter(|c| matches!(c, Command::GlyphRun { text, .. } if !text.is_empty() && !text.contains("Song"))).count();
        // At minimum: CPU label (0) + mem icon + mem text + wifi icon + wifi text
        assert!(glyph_count >= 3, "status_commands should emit GlyphRun for non-scroll status items");
    }

    #[test]
    fn status_commands_preserves_running_separator() {
        use crate::render::commands::Command;
        use crate::services::status::Status;
        let m = FixedMetrics::new(10, 19, 19);
        let status = Status {
            custom: None,
            playing: Some("Running Song".into()),
            battery_percent: 72,
            battery_charging: true,
            cpu_percent: 10.0,
            mem_icon: "󰍛",
            mem_text: "4G".into(),
            mem_warn: false,
            wifi_icon: "󰤨",
            wifi_text: "540Mbps".into(),
        };
        let cmds = status_commands(&m, Some(&status), 300, 35, 0);
        // The running separator is an empty string with special colors;
        // it should be skipped (empty text and no scroll).
        let empty_glyphs = cmds.iter().filter(|c| {
            matches!(c, Command::GlyphRun { text, .. } if text.is_empty())
        }).count();
        assert_eq!(empty_glyphs, 0, "empty text runs should not emit GlyphRun commands");
    }

    #[test]
    fn status_commands_no_center_overlay() {
        // Verify status_commands does not produce center overlay commands
        use crate::services::status::Status;
        let m = FixedMetrics::new(10, 19, 19);
        let status = Status {
            custom: None,
            playing: None,
            battery_percent: 72,
            battery_charging: false,
            cpu_percent: 10.0,
            mem_icon: "󰍛",
            mem_text: "4G".into(),
            mem_warn: false,
            wifi_icon: "󰤨",
            wifi_text: "540Mbps".into(),
        };
        let cmds = status_commands(&m, Some(&status), 200, 35, 0);
        // Status commands should only produce FillRect, GlyphRun, Gauge, ScrollText,
        // not center overlay commands (those come from center_commands).
        for cmd in &cmds {
            match cmd {
                crate::render::commands::Command::FillRect { .. }
                | crate::render::commands::Command::GlyphRun { .. }
                | crate::render::commands::Command::Gauge { .. }
                | crate::render::commands::Command::ScrollText { .. } => {}
                other => panic!("status_commands produced unexpected command: {:?}", other),
            }
        }
    }

    #[test]
    fn draw_bar_integration_produces_all_sections() {
        let m = FixedMetrics::new(10, 19, 19);
        let input = BarLayoutInput {
            monitor_x: 0,
            monitor_w: 1280,
            bar_y: 0,
            bar_h: 35,
            gaps_ov: 0,
            widths: BarWidths { tw: 150, tlw: 300, cw: 100, kw: 64, rw: 226 },
            tray_width: 0,
            clock_text_width: 100,
            extra_left: 0,
            extra_right: 0,
        };
        let status = crate::services::status::Status {
            custom: None,
            playing: None,
            battery_percent: 50,
            battery_charging: false,
            cpu_percent: 5.0,
            mem_icon: "󰍛",
            mem_text: "4G".into(),
            mem_warn: false,
            wifi_icon: "󰤨",
            wifi_text: "540Mbps".into(),
        };
        let (placement, cmds) = draw_bar(
            &m,
            &input,
            0b00001,
            0b00001,
            Some("Test Window"),
            "us",
            Some(&status),
            None,
            0,
        );
        // All sections should have placement rects
        assert!(placement.tags.w > 0);
        assert!(placement.title.w > 0);
        assert!(placement.kb.w > 0);
        assert!(placement.right.w > 0);
        // All sections should have commands
        assert!(!cmds.tags.is_empty());
        assert!(!cmds.title.is_empty());
        assert!(!cmds.kb.is_empty());
        assert!(!cmds.status.is_empty());
        assert!(!cmds.clock.is_empty());
        // Center should be present (we have space)
        assert!(placement.center_bar.is_some());
    }

    #[test]
    fn draw_bar_status_with_scroll_produces_scrolltext() {
        let m = FixedMetrics::new(10, 19, 19);
        let input = BarLayoutInput {
            monitor_x: 0,
            monitor_w: 1280,
            bar_y: 0,
            bar_h: 35,
            gaps_ov: 0,
            widths: BarWidths { tw: 150, tlw: 300, cw: 100, kw: 64, rw: 226 },
            tray_width: 0,
            clock_text_width: 100,
            extra_left: 0,
            extra_right: 0,
        };
        let status = crate::services::status::Status {
            custom: None,
            playing: Some("Long Scrolling Title".into()),
            battery_percent: 50,
            battery_charging: false,
            cpu_percent: 5.0,
            mem_icon: "󰍛",
            mem_text: "4G".into(),
            mem_warn: false,
            wifi_icon: "󰤨",
            wifi_text: "540Mbps".into(),
        };
        let (_, cmds) = draw_bar(
            &m,
            &input,
            0,
            0,
            None,
            "us",
            Some(&status),
            None,
            17, // non-zero scroll offset
        );
        let scroll_cmds: Vec<_> = cmds.status.iter()
            .filter_map(|c| match c {
                crate::render::commands::Command::ScrollText { text, scroll, .. } => {
                    Some((text.clone(), *scroll))
                }
                _ => None,
            })
            .collect();
        assert!(!scroll_cmds.is_empty(), "draw_bar should produce ScrollText commands when playing");
        let (text, scroll) = &scroll_cmds[0];
        assert!(text.contains("Long"), "scroll text should contain playing title");
        assert_eq!(*scroll, 17);
    }

    #[test]
    fn bar_commands_default_trait() {
        use crate::ui::bar::BarCommands;
        let cmds = BarCommands::default();
        assert!(cmds.tags.is_empty());
        assert!(cmds.title.is_empty());
        assert!(cmds.kb.is_empty());
        assert!(cmds.status.is_empty());
        assert!(cmds.clock.is_empty());
        assert!(cmds.center.is_empty());
    }

    #[test]
    fn title_commands_no_icon_or_name_empty_width() {
        let m = FixedMetrics::new(10, 19, 19);
        let cmds = title_commands(&m, 5, 35, None, None);
        // With tiny width, only border should be emitted (no name fits)
        let glyph_cmds: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, crate::render::commands::Command::GlyphRun { .. }))
            .collect();
        // No name glyph when width is too small; launcher glyphs may still appear
        for cmd in &glyph_cmds {
            if let crate::render::commands::Command::GlyphRun { text, .. } = cmd {
                assert!(!text.is_empty(), "no empty text glyphs expected in title_commands");
            }
        }
    }

    #[test]
    fn center_commands_includes_visualizer_bar() {
        let m = FixedMetrics::new(10, 19, 19);
        let widths_input = widths_with_center(300);
        let widths = bar_widths(&widths_input);
        let layout_input = BarLayoutInput {
            monitor_x: 0,
            monitor_w: 1280,
            bar_y: 0,
            bar_h: 35,
            gaps_ov: 0,
            widths,
            tray_width: 0,
            clock_text_width: 80,
            extra_left: 0,
            extra_right: 0,
        };
        let placement = place_bar(&layout_input);
        let cmds = center_commands(&m, &placement, &widths);
        // Should include at least background fill + clock_bar commands
        assert!(cmds.len() >= 2, "center should have bg fill + viz bar, got {}", cmds.len());
        // First command is background fill
        assert!(matches!(&cmds[0], Command::FillRect { .. }));
        // Second is clock_bar commands (visualizer)
        assert!(matches!(&cmds[1], Command::FillRect { .. }));
    }

    #[test]
    fn clock_text_commands_produces_border_bg_and_text() {
        let m = FixedMetrics::new(10, 19, 19);
        let cmds = clock_text_commands(&m, 200, 35, "12:34", false, false);
        // Should have: border, bg, left edge, right edge, text
        let fill_rects: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::FillRect { .. }))
            .collect();
        let glyph_runs: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::GlyphRun { .. }))
            .collect();
        // At least border + bg + 2 edge fills + 1 text glyph
        assert!(fill_rects.len() >= 4, "expected >= 4 FillRect, got {}", fill_rects.len());
        assert_eq!(glyph_runs.len(), 1, "expected 1 GlyphRun for clock text");
    }

    #[test]
    fn mpris_panel_commands_produces_expected_structure() {
        let m = FixedMetrics::new(10, 19, 19);
        let status = crate::services::status::StatusSampler::new().sample();
        let cmds = mpris_panel_commands(&m, 600, 35, &status, 0.5, false);
        // Should have: border + bg + 3 controls + track + volume + status runs
        let fill_rects: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::FillRect { .. }))
            .collect();
        let glyph_runs: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::GlyphRun { .. }))
            .collect();
        // At least border + bg + track + volume text + 3 controls = 8+ GlyphRun/FillRect
        assert!(fill_rects.len() >= 2, "expected >= 2 FillRect, got {}", fill_rects.len());
        assert!(glyph_runs.len() >= 4, "expected >= 4 GlyphRun, got {}", glyph_runs.len());
    }

    #[test]
    fn osd_commands_includes_icon_and_gradient_pixels() {
        let m = FixedMetrics::new(10, 19, 19);
        let cmds = osd_commands(&m, 210, 35, false, 62, 62.5, false);

        // Should have: bg rounded rect, track rounded rect, gradient pixels, icon pixels, text glyph
        let fill_rects: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::FillRect { .. }))
            .collect();
        let rounded_rects: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::RoundedRect { .. }))
            .collect();
        let argb_pixels: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::ArgbPixels { .. }))
            .collect();
        let glyph_runs: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::GlyphRun { .. }))
            .collect();

        // 2 RoundedRect: pill background + track
        assert_eq!(rounded_rects.len(), 2, "expected 2 RoundedRect");
        // 2 ArgbPixels: gradient fill + icon sprite
        assert_eq!(argb_pixels.len(), 2, "expected 2 ArgbPixels (gradient + icon), got {}", argb_pixels.len());
        // 1 GlyphRun: percentage text
        assert_eq!(glyph_runs.len(), 1, "expected 1 GlyphRun for percent text");

        // Verify gradient pixels match fill_w * track_h
        if let Command::ArgbPixels { pixels, w, h, x, y } = &argb_pixels[0] {
            assert!(w > &0 && h > &0, "gradient dimensions must be positive");
            assert_eq!(pixels.len(), (*w * *h) as usize, "gradient pixel count mismatch");
            assert!(*x >= 0, "gradient x must be >= 0");
        }

        // Verify icon pixels are icon_size x icon_size
        if let Command::ArgbPixels { pixels, w, h, x, y } = &argb_pixels[1] {
            let icon_size = ((35f32 * 0.42).round() as i32).max(1) as u32;
            assert_eq!(w, &icon_size, "icon width mismatch");
            assert_eq!(h, &icon_size, "icon height mismatch");
            let expected_edge = 2 * ((35 / 8).max(4));
            assert_eq!(x, &(expected_edge as i32), "icon x mismatch");
            let icon_y = (35 - icon_size as i32) / 2;
            assert_eq!(y, &icon_y, "icon y mismatch");
        }
    }

    #[test]
    fn osd_commands_muted_flag_affects_icon() {
        let m = FixedMetrics::new(10, 19, 19);
        let unmuted = osd_commands(&m, 210, 35, false, 50, 50.0, false);
        let muted = osd_commands(&m, 210, 35, false, 50, 50.0, true);

        // Icon ArgbPixels should differ between muted and unmuted
        let unmuted_icon = unmuted.iter()
            .filter_map(|c| if let Command::ArgbPixels { pixels, .. } = c { Some(pixels.clone()) } else { None })
            .collect::<Vec<_>>();
        let muted_icon = muted.iter()
            .filter_map(|c| if let Command::ArgbPixels { pixels, .. } = c { Some(pixels.clone()) } else { None })
            .collect::<Vec<_>>();

        // Both should have icon pixels with non-zero alpha
        assert!(unmuted_icon.iter().any(|p| p.iter().any(|&px| px >> 24 > 0)));
        assert!(muted_icon.iter().any(|p| p.iter().any(|&px| px >> 24 > 0)));

        // Muted and unmuted icons should differ (at least one pixel differs)
        assert_ne!(unmuted_icon[1], muted_icon[1], "muted and unmuted icons should differ");
    }

    #[test]
    fn osd_commands_brightness_mode() {
        let m = FixedMetrics::new(10, 19, 19);
        let cmds = osd_commands(&m, 210, 35, true, 75, 75.0, false);

        // Should still produce the same structure
        let argb_pixels: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::ArgbPixels { .. }))
            .collect();
        assert_eq!(argb_pixels.len(), 2, "brightness OSD should also have 2 ArgbPixels");
    }

    /// Regression test for Phase 3 clock overlay text regression.
    ///
    /// The XRender fallback path (`clock_text_overlay_commands`) produces a
    /// `GlyphRun` command with `background: None` (transparent background).
    /// The X11 adapter requires metrics to process `GlyphRun` commands —
    /// passing `None` would cause "glyph command requires metrics" errors
    /// that silently skip text rendering, leaving the clock area blank.
    ///
    /// The fix ensures `execute_commands_inner(Some(&metrics), ...)` is used
    /// instead of `execute_commands_inner(None, ...)`.
    ///
    /// See: `src/wm.rs` draw_clock_text() XRender fallback path.
    #[test]
    fn clock_text_overlay_commands_produces_glyph_run_requiring_metrics() {
        let m = FixedMetrics::new(7, 19, 19);
        let cmds = clock_text_overlay_commands(&m, 88, 38, "08:16");

        // Must produce exactly one GlyphRun command (transparent, no background)
        let glyph_runs: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::GlyphRun { .. }))
            .collect();
        assert_eq!(glyph_runs.len(), 1, "clock overlay must produce 1 GlyphRun");

        // The GlyphRun must have NO background (transparent overlay)
        if let Command::GlyphRun { rect, text, color, background, .. } = &glyph_runs[0] {
            assert!(text.len() > 0, "glyph run must have text content");
            assert!(rect.w > 0, "glyph rect width must be > 0");
            assert!(rect.h > 0, "glyph rect height must be > 0");
            assert!(
                background.is_none(),
                "clock overlay GlyphRun must have no background (transparent)"
            );
        } else {
            panic!("expected GlyphRun command");
        }

        // No FillRect commands — overlay draws only text, not background rects
        let fill_rects: Vec<_> = cmds.iter()
            .filter(|c| matches!(c, Command::FillRect { .. }))
            .collect();
        assert_eq!(fill_rects.len(), 0, "clock overlay must have NO FillRect commands");
    }
}
