//! Pure layout geometry: placing the tree and the shared zone shapes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::{Point, Rectangle, Size, Vector};

use super::pane::Panes;
use super::params::Params;
use super::tree::{Axis, Node, SplitId, Zone};

/// A divider that can be dragged.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Handle {
    pub(crate) id: SplitId,
    pub(crate) axis: Axis,
    pub(crate) hit: Rectangle,
    /// The whole area the split occupies, for converting the pointer to a ratio.
    pub(crate) container: Rectangle,
}

/// Placed panes and dividers.
#[derive(Debug, Default)]
pub(crate) struct Geo {
    pub(crate) leaves: Panes<Rectangle>,
    pub(crate) handles: Vec<Handle>,
}

/// Per-pane openness: 1 when shown, 0 when hidden.
pub(crate) fn openness(shown: &Panes<bool>) -> Panes<f32> {
    shown.map(|on| if on { 1.0 } else { 0.0 })
}

/// Places `node` into `rect`; hidden subtrees collapse to nothing.
pub(crate) fn place(
    node: &Node,
    rect: Rectangle,
    p: &Panes<f32>,
    spacing: f32,
    interactive: bool,
    out: &mut Geo,
) {
    match node {
        Node::Leaf(k) => out.leaves[*k] = rect,
        Node::Split {
            id,
            axis,
            ratio,
            a,
            b,
        } => {
            let (pa, pb) = (a.openness(p), b.openness(p));
            let total = if *axis == Axis::Row {
                rect.width
            } else {
                rect.height
            };
            let gap = spacing * pa.min(pb);
            let avail = (total - gap).max(0.0);
            let (wa, wb) = (ratio * pa, (1.0 - ratio) * pb);
            let sum = wa + wb;
            let (la, lb) = if sum <= 1e-4 {
                (0.0, 0.0)
            } else {
                (avail * wa / sum, avail * wb / sum)
            };
            let slot = |off: f32, l: f32| match axis {
                Axis::Row => {
                    Rectangle::new(Point::new(rect.x + off, rect.y), Size::new(l, rect.height))
                }
                Axis::Col => {
                    Rectangle::new(Point::new(rect.x, rect.y + off), Size::new(rect.width, l))
                }
            };
            let (ra, rb) = (slot(0.0, la), slot(la + gap, lb));
            if interactive && pa >= 0.999 && pb >= 0.999 {
                let g = 3.0;
                let hit = match axis {
                    Axis::Row => Rectangle::new(
                        Point::new(ra.x + ra.width - g, rect.y),
                        Size::new(spacing + 2.0 * g, rect.height),
                    ),
                    Axis::Col => Rectangle::new(
                        Point::new(rect.x, ra.y + ra.height - g),
                        Size::new(rect.width, spacing + 2.0 * g),
                    ),
                };
                out.handles.push(Handle {
                    id: *id,
                    axis: *axis,
                    hit,
                    container: rect,
                });
            }
            place(a, ra, p, spacing, interactive, out);
            place(b, rb, p, spacing, interactive, out);
        }
    }
}

/// `r` moved by `by`.
pub(crate) fn translate(r: Rectangle, by: Vector) -> Rectangle {
    Rectangle {
        x: r.x + by.x,
        y: r.y + by.y,
        ..r
    }
}

/// Whether `r` has a visible area.
pub(crate) fn visible(r: Rectangle) -> bool {
    r.width > 0.5 && r.height > 0.5
}

/// The swap square: a fraction of the smaller side, so tall and wide panes keep a usable centre.
pub(crate) fn center_rect(r: Rectangle, p: &Params) -> Rectangle {
    let side = r.width.min(r.height) * 2.0 * p.swap_half;
    Rectangle::new(
        Point::new(r.center_x() - side / 2.0, r.center_y() - side / 2.0),
        Size::new(side, side),
    )
}

/// Centre swaps; outside it each point belongs to one edge zone, split by the diagonals.
pub(crate) fn pane_zone(r: Rectangle, at: Point, p: &Params) -> Zone {
    if center_rect(r, p).contains(at) {
        return Zone::Center;
    }
    let (dx, dy) = (at.x - r.center_x(), at.y - r.center_y());
    match (dx.abs() > dy.abs(), dx < 0.0, dy < 0.0) {
        (true, true, _) => Zone::Left,
        (true, false, _) => Zone::Right,
        (false, _, true) => Zone::Top,
        (false, _, false) => Zone::Bottom,
    }
}

/// The convex outline of an edge zone, ignoring the swap square.
fn zone_poly(r: Rectangle, zone: Zone) -> [Point; 5] {
    let (cx, cy) = (r.center_x(), r.center_y());
    let d = r.width.min(r.height) / 2.0;
    let (l, t, rt, b) = (r.x, r.y, r.x + r.width, r.y + r.height);
    let m = Point::new(cx, cy);
    let p = Point::new;
    match zone {
        Zone::Left => [
            m,
            p(cx - d, cy - d),
            p(l, cy - d),
            p(l, cy + d),
            p(cx - d, cy + d),
        ],
        Zone::Right => [
            m,
            p(cx + d, cy - d),
            p(rt, cy - d),
            p(rt, cy + d),
            p(cx + d, cy + d),
        ],
        Zone::Top => [
            m,
            p(cx - d, cy - d),
            p(cx - d, t),
            p(cx + d, t),
            p(cx + d, cy - d),
        ],
        Zone::Bottom | Zone::Center => [
            m,
            p(cx - d, cy + d),
            p(cx - d, b),
            p(cx + d, b),
            p(cx + d, cy + d),
        ],
    }
}

/// Thin rectangles that tile an edge zone (minus the swap square), for drawing it.
pub(crate) fn zone_strips(r: Rectangle, zone: Zone, p: &Params, step: f32) -> Vec<Rectangle> {
    let mut out = Vec::new();
    if step <= 0.0 {
        return out;
    }
    let c = center_rect(r, p);
    let d = r.width.min(r.height) / 2.0;
    let (cx, cy) = (r.center_x(), r.center_y());
    let horizontal = matches!(zone, Zone::Left | Zone::Right);
    let (lo, hi) = if horizontal {
        (r.y, r.y + r.height)
    } else {
        (r.x, r.x + r.width)
    };
    let (c_lo, c_hi, c_edge) = if horizontal {
        (c.y, c.y + c.height, (c.x, c.x + c.width))
    } else {
        (c.x, c.x + c.width, (c.y, c.y + c.height))
    };
    let mut s0 = lo;
    while s0 < hi {
        let s1 = (s0 + step).min(hi);
        let mid = f32::midpoint(s0, s1);
        // Depth of the zone along the strip's own axis, from the centre outward.
        let off = if horizontal {
            (mid - cy).abs()
        } else {
            (mid - cx).abs()
        };
        let in_c = mid > c_lo && mid < c_hi;
        let (from, to) = match zone {
            Zone::Left => (r.x, if in_c { c_edge.0 } else { cx - off }),
            Zone::Right => (if in_c { c_edge.1 } else { cx + off }, r.x + r.width),
            Zone::Top => (r.y, if in_c { c_edge.0 } else { cy - off }),
            Zone::Bottom | Zone::Center => (if in_c { c_edge.1 } else { cy + off }, r.y + r.height),
        };
        if off <= d && to - from >= 0.5 {
            out.push(if horizontal {
                Rectangle::new(Point::new(from, s0), Size::new(to - from, s1 - s0))
            } else {
                Rectangle::new(Point::new(s0, from), Size::new(s1 - s0, to - from))
            });
        }
        s0 += step;
    }
    out
}

/// The strip along one outer edge of the dock that docks to it.
pub(crate) fn outer_band(dock: Rectangle, zone: Zone, p: &Params) -> Rectangle {
    let bx = (dock.width * p.outer_frac).clamp(p.outer_min, p.outer_max);
    let by = (dock.height * p.outer_frac).clamp(p.outer_min, p.outer_max);
    match zone {
        Zone::Left => Rectangle::new(dock.position(), Size::new(bx, dock.height)),
        Zone::Right => Rectangle::new(
            Point::new(dock.x + dock.width - bx, dock.y),
            Size::new(bx, dock.height),
        ),
        Zone::Top => Rectangle::new(dock.position(), Size::new(dock.width, by)),
        Zone::Bottom | Zone::Center => Rectangle::new(
            Point::new(dock.x, dock.y + dock.height - by),
            Size::new(dock.width, by),
        ),
    }
}

/// Distance from `p` to `r` (0 inside).
pub(crate) fn dist_to_rect(r: Rectangle, p: Point) -> f32 {
    let dx = (r.x - p.x).max(p.x - (r.x + r.width)).max(0.0);
    let dy = (r.y - p.y).max(p.y - (r.y + r.height)).max(0.0);
    dx.hypot(dy)
}

fn dist_to_segment(a: Point, b: Point, p: Point) -> f32 {
    let (abx, aby) = (b.x - a.x, b.y - a.y);
    let len2 = abx * abx + aby * aby;
    let t = if len2 <= 0.0 {
        0.0
    } else {
        (((p.x - a.x) * abx + (p.y - a.y) * aby) / len2).clamp(0.0, 1.0)
    };
    (p.x - (a.x + t * abx)).hypot(p.y - (a.y + t * aby))
}

fn dist_to_convex(poly: &[Point], p: Point) -> f32 {
    let edges = || {
        poly.iter()
            .copied()
            .zip(poly.iter().copied().cycle().skip(1))
    };
    let side = |a: Point, b: Point| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
    let sides: Vec<f32> = edges().map(|(a, b)| side(a, b)).collect();
    if sides.iter().all(|v| *v >= 0.0) || sides.iter().all(|v| *v <= 0.0) {
        return 0.0;
    }
    edges()
        .map(|(a, b)| dist_to_segment(a, b, p))
        .fold(f32::INFINITY, f32::min)
}

/// How far the pointer is from the area of a pane zone (0 inside it).
pub(crate) fn dist_to_pane_zone(r: Rectangle, zone: Zone, p: Point, prm: &Params) -> f32 {
    let c = center_rect(r, prm);
    if zone == Zone::Center {
        return dist_to_rect(c, p);
    }
    // Inside the swap rect the edge zones are bounded by its sides.
    if c.contains(p) {
        return match zone {
            Zone::Left => p.x - c.x,
            Zone::Right => c.x + c.width - p.x,
            Zone::Top => p.y - c.y,
            Zone::Bottom | Zone::Center => c.y + c.height - p.y,
        };
    }
    dist_to_convex(&zone_poly(r, zone), p)
}
