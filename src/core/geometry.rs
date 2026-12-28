/// Shared geometry primitives: rectangles, gaps, edge/corner resize zones.
/// Extracted from `tree.rs` to be independent of any display backend.

/// A rectangular area with top-left origin and width/height.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w as i32 && py < self.y + self.h as i32
    }

    /// Splits the rect with `gap` pixels between the halves. The first half
    /// gets `ratio` of the space.
    pub fn split(self, side_by_side: bool, gap: i32, ratio: f64) -> (Rect, Rect) {
        let gap = gap.max(0);
        if side_by_side {
            let total = (self.w as i32 - gap).max(0);
            let w1 = first_len(total, ratio);
            (
                Rect {
                    w: w1 as u32,
                    ..self
                },
                Rect {
                    x: self.x + w1 + gap,
                    w: (total - w1) as u32,
                    ..self
                },
            )
        } else {
            let total = (self.h as i32 - gap).max(0);
            let h1 = first_len(total, ratio);
            (
                Rect {
                    h: h1 as u32,
                    ..self
                },
                Rect {
                    y: self.y + h1 + gap,
                    h: (total - h1) as u32,
                    ..self
                },
            )
        }
    }
}

/// The first half's length out of `total` pixels at `ratio`, rounded down.
pub fn first_len(total: i32, ratio: f64) -> i32 {
    ((total as f64 * ratio) + 1e-6)
        .floor()
        .clamp(0.0, total as f64) as i32
}

/// dwm's `gappoh`, `gappov`, `gappih` and `gappiv` after the enable switch.
/// `oh` and `ov` are the outer margins, `ih` the gap between stacked windows
/// and `iv` the gap between side-by-side windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gaps {
    pub oh: i32,
    pub ov: i32,
    pub ih: i32,
    pub iv: i32,
}

/// Which outer margin of the tiling area a drop landed in. The top margin
/// includes the bar strip above the work area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

/// The edges a resize drag from `(px, py)` moves, as `(left, right, top, bottom)`.
/// The press picks a side per axis when it is in that side's outer third, so
/// an edge's middle moves one edge and a corner moves two. A press in the
/// middle of both axes moves only the nearest edge.
pub fn resize_edges(rect: Rect, (px, py): (i32, i32)) -> (bool, bool, bool, bool) {
    let third_w = rect.w as i32 / 3;
    let third_h = rect.h as i32 / 3;
    let left = px < rect.x + third_w;
    let right = px >= rect.x + rect.w as i32 - third_w;
    let top = py < rect.y + third_h;
    let bottom = py >= rect.y + rect.h as i32 - third_h;
    if !(left || right || top || bottom) {
        let dists = [
            (px - rect.x, 0),
            (rect.x + rect.w as i32 - px, 1),
            (py - rect.y, 2),
            (rect.y + rect.h as i32 - py, 3),
        ];
        let nearest = dists.iter().min_by_key(|(d, _)| *d).map_or(0, |(_, i)| *i);
        return (nearest == 0, nearest == 1, nearest == 2, nearest == 3);
    }
    (left, right, top, bottom)
}

/// The edges each hover zone of `edge_zones` stands for, as
/// `(left, right, top, bottom)`, in the same order.
pub const ZONE_EDGES: [(bool, bool, bool, bool); 8] = [
    (true, false, false, false),
    (false, true, false, false),
    (false, false, true, false),
    (false, false, false, true),
    (true, false, true, false),
    (false, true, true, false),
    (true, false, false, true),
    (false, true, false, true),
];

/// The hover zones along the edges of `rect`: `outer` pixels outside the frame
/// and `inner` pixels inside it, then the four corner boxes. Corners are cut
/// `corner` pixels before the physical corner, so the diagonal corner grip is
/// long instead of a tiny square. Side zones stop where that cut begins and the
/// corner boxes take over; the caller cuts each corner box along that diagonal
/// and keeps the whole corner-side triangle hoverable.
pub fn edge_zones(rect: Rect, outer: i32, inner: i32, corner: i32) -> [Rect; 8] {
    let (x, y) = (rect.x, rect.y);
    let (w, h) = (rect.w as i32, rect.h as i32);
    let min_dim = w.min(h).max(1);
    let i = inner.clamp(0, min_dim / 2);
    let o = outer.clamp(0, min_dim / 2);
    let k = corner.clamp(i, min_dim / 2);
    let t = (i + o).max(1) as u32;
    let c = (k + o).max(1) as u32;
    let side_h = (h - 2 * k).max(0) as u32;
    let mid_w = (w - 2 * k).max(0) as u32;
    let (lx, ty) = (x - o, y - o);
    let (rx, by) = (x + w - k, y + h - k);
    [
        Rect {
            x: lx,
            y: y + k,
            w: t,
            h: side_h,
        },
        Rect {
            x: x + w - i,
            y: y + k,
            w: t,
            h: side_h,
        },
        Rect {
            x: x + k,
            y: ty,
            w: mid_w,
            h: t,
        },
        Rect {
            x: x + k,
            y: y + h - i,
            w: mid_w,
            h: t,
        },
        Rect {
            x: lx,
            y: ty,
            w: c,
            h: c,
        },
        Rect {
            x: rx,
            y: ty,
            w: c,
            h: c,
        },
        Rect {
            x: lx,
            y: by,
            w: c,
            h: c,
        },
        Rect {
            x: rx,
            y: by,
            w: c,
            h: c,
        },
    ]
}

/// The clickable part of a corner hover zone, as one-pixel rows. The zone is a
/// large box reaching `corner` pixels in from the physical corner. The inner
/// corner of that box (the one facing the window centre) is cut off along the
/// diagonal that joins the two neighbouring `thickness`-wide side zones, and
/// everything from that cut out to the physical corner stays hoverable. This
/// gives the two-axis resize a large corner grip and keeps it continuous with
/// the side zones. `corner` indexes `ZONE_EDGES[4..]`: top-left, top-right,
/// bottom-left, bottom-right.
pub fn corner_zone_rows(w: u32, h: u32, thickness: u32, corner: usize) -> Vec<Rect> {
    let (w, h) = (w.max(1), h.max(1));
    // The cut joins the inner corners of the two side zones, which stop
    // `thickness` pixels short of the box edge.
    let t = thickness.max(1);
    let cut = w.saturating_sub(1).saturating_add(t.saturating_sub(1));
    // Mirror the pixel into the top-left frame so all four corners share one
    // test. The physical corner stays clickable; only the inner triangle
    // facing the window centre is cut away.
    let inside = |x: u32, y: u32| -> bool {
        let (x, y) = match corner {
            0 => (x, y),
            1 => (w - 1 - x, y),
            2 => (x, h - 1 - y),
            _ => (w - 1 - x, h - 1 - y),
        };
        x + y <= cut
    };
    let mut rows = Vec::new();
    for y in 0..h {
        let mut x = 0;
        while x < w {
            if !inside(x, y) {
                x += 1;
                continue;
            }
            let start = x;
            while x < w && inside(x, y) {
                x += 1;
            }
            rows.push(Rect {
                x: start as i32,
                y: y as i32,
                w: x - start,
                h: 1,
            });
        }
    }
    rows
}

/// Moves the chosen edges of `rect` by the drag offset `(dx, dy)`. The opposite
/// edges stay put, and a size never drops below one pixel.
pub fn resize_rect(
    rect: Rect,
    (left, right, top, bottom): (bool, bool, bool, bool),
    (dx, dy): (i32, i32),
) -> Rect {
    let mut r = rect;
    if left {
        let w = (rect.w as i32 - dx).max(1);
        r.x = rect.x + rect.w as i32 - w;
        r.w = w as u32;
    }
    if right {
        r.w = (rect.w as i32 + dx).max(1) as u32;
    }
    if top {
        let h = (rect.h as i32 - dy).max(1);
        r.y = rect.y + rect.h as i32 - h;
        r.h = h as u32;
    }
    if bottom {
        r.h = (rect.h as i32 + dy).max(1) as u32;
    }
    r
}

/// The area inside the outer margins of `rect`.
pub fn inset(rect: Rect, gaps: &Gaps) -> Rect {
    Rect {
        x: rect.x + gaps.ov,
        y: rect.y + gaps.oh,
        w: (rect.w as i32 - 2 * gaps.ov).max(0) as u32,
        h: (rect.h as i32 - 2 * gaps.oh).max(0) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_inset_outer_gaps() {
        let screen = Rect {
            x: 100,
            y: 50,
            w: 1000,
            h: 500,
        };
        let gaps = Gaps {
            oh: 14,
            ov: 20,
            ih: 0,
            iv: 0,
        };
        assert_eq!(
            inset(screen, &gaps),
            Rect {
                x: 120,
                y: 64,
                w: 960,
                h: 472
            }
        );
    }

    #[test]
    fn test_resize_edges_follow_press_zone() {
        let r = Rect {
            x: 0,
            y: 0,
            w: 300,
            h: 300,
        };
        assert_eq!(resize_edges(r, (290, 10)), (false, true, true, false));
        assert_eq!(resize_edges(r, (5, 150)), (true, false, false, false));
        assert_eq!(resize_edges(r, (150, 295)), (false, false, false, true));
        assert_eq!(resize_edges(r, (10, 290)), (true, false, false, true));
        assert_eq!(resize_edges(r, (150, 150)), (true, false, false, false));
        assert_eq!(resize_edges(r, (150, 110)), (false, false, true, false));
        assert_eq!(resize_edges(r, (200, 150)), (false, true, false, false));
    }

    #[test]
    fn test_edge_zones_straddle_frame_without_overlap() {
        let r = Rect {
            x: 10,
            y: 20,
            w: 300,
            h: 200,
        };
        // 2 px outside the frame, 2 px inside it, corners cut 24 px early.
        let z = edge_zones(r, 2, 2, 24);
        assert_eq!(
            z[0],
            Rect {
                x: 8,
                y: 44,
                w: 4,
                h: 152
            }
        );
        assert_eq!(
            z[1],
            Rect {
                x: 308,
                y: 44,
                w: 4,
                h: 152
            }
        );
        assert_eq!(
            z[2],
            Rect {
                x: 34,
                y: 18,
                w: 252,
                h: 4
            }
        );
        assert_eq!(
            z[3],
            Rect {
                x: 34,
                y: 218,
                w: 252,
                h: 4
            }
        );
        assert_eq!(
            z[4],
            Rect {
                x: 8,
                y: 18,
                w: 26,
                h: 26
            }
        );
        assert_eq!(
            z[7],
            Rect {
                x: 286,
                y: 196,
                w: 26,
                h: 26
            }
        );
        // Both halves of the border are covered, but not the content beyond.
        assert!(z[0].contains(9, 100) && z[0].contains(11, 100));
        assert!(!z[0].contains(12, 100));
        // The side zone stops where the 24 px corner cut begins; the corner box
        // takes over from there.
        assert!(!z[0].contains(9, 43) && z[4].contains(9, 43));
        assert!(!z[2].contains(33, 19) && z[4].contains(33, 19));
    }

    #[test]
    fn test_corner_zone_rows_keep_the_corner_side_of_the_cut() {
        // A 26x26 top-left box with 4 px side zones: the diagonal joins the
        // inner corners of the side zones at (25, 3) and (3, 25). Everything
        // from that cut out to the physical corner (0, 0) stays hoverable.
        let rows = corner_zone_rows(26, 26, 4, 0);
        let covered = |x: i32, y: i32| rows.iter().any(|r| r.contains(x, y));
        assert!(covered(0, 0) && covered(1, 0) && covered(0, 1));
        assert!(covered(25, 0) && covered(0, 25) && covered(25, 3) && covered(3, 25));
        assert!(covered(24, 4) && covered(4, 24));
        // Only the inner triangle facing the window centre is cut away.
        assert!(!covered(25, 25) && !covered(24, 24) && !covered(25, 4));
        // 26*26 minus the 253-pixel inner triangle.
        assert_eq!(rows.iter().map(|r| r.w * r.h).sum::<u32>(), 423);

        // Each other corner cuts its inner triangle and keeps its physical
        // corner.
        let top_right = corner_zone_rows(26, 26, 4, 1);
        let covered = |x: i32, y: i32| top_right.iter().any(|r| r.contains(x, y));
        assert!(covered(25, 0) && covered(24, 0) && covered(25, 1));
        assert!(covered(0, 0) && covered(0, 3) && covered(25, 25));
        assert!(!covered(0, 25) && !covered(0, 24) && !covered(1, 25));
        assert_eq!(top_right.iter().map(|r| r.w * r.h).sum::<u32>(), 423);

        let bottom_left = corner_zone_rows(26, 26, 4, 2);
        let covered = |x: i32, y: i32| bottom_left.iter().any(|r| r.contains(x, y));
        assert!(covered(0, 25) && covered(0, 24) && covered(1, 25));
        assert!(covered(0, 0) && covered(3, 0) && covered(25, 25));
        assert!(!covered(25, 0) && !covered(24, 0) && !covered(25, 1));
        assert_eq!(bottom_left.iter().map(|r| r.w * r.h).sum::<u32>(), 423);

        let bottom_right = corner_zone_rows(26, 26, 4, 3);
        let covered = |x: i32, y: i32| bottom_right.iter().any(|r| r.contains(x, y));
        assert!(covered(25, 25) && covered(24, 25) && covered(25, 24));
        assert!(!covered(0, 0) && !covered(1, 0) && !covered(0, 1));
        assert!(covered(25, 0) && covered(0, 25));
        assert_eq!(bottom_right.iter().map(|r| r.w * r.h).sum::<u32>(), 423);
    }

    #[test]
    fn test_resize_rect_moves_only_chosen_edges() {
        let r = Rect {
            x: 0,
            y: 0,
            w: 300,
            h: 300,
        };
        let top_right = resize_edges(r, (290, 10));
        assert_eq!(
            resize_rect(r, top_right, (20, 30)),
            Rect {
                x: 0,
                y: 30,
                w: 320,
                h: 270
            }
        );
        let left = resize_edges(r, (5, 150));
        assert_eq!(
            resize_rect(r, left, (-10, 40)),
            Rect {
                x: -10,
                y: 0,
                w: 310,
                h: 300
            }
        );
        let bottom = resize_edges(r, (150, 295));
        assert_eq!(
            resize_rect(r, bottom, (50, 20)),
            Rect {
                x: 0,
                y: 0,
                w: 300,
                h: 320
            }
        );
    }

    #[test]
    fn test_resize_rect_keeps_one_pixel_minimum() {
        let r = Rect {
            x: 0,
            y: 0,
            w: 300,
            h: 300,
        };
        let left = resize_edges(r, (5, 150));
        assert_eq!(
            resize_rect(r, left, (400, 0)),
            Rect {
                x: 299,
                y: 0,
                w: 1,
                h: 300
            }
        );
    }

    #[test]
    fn test_first_len_boundaries() {
        assert_eq!(first_len(1000, 0.5), 500);
        assert_eq!(first_len(1000, 0.0), 0);
        assert_eq!(first_len(1000, 1.0), 1000);
        assert_eq!(first_len(1000, 0.333), 333);
        assert_eq!(first_len(0, 0.5), 0);
    }
}
