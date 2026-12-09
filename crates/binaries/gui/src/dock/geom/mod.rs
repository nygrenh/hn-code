//! Pure layout geometry: placing the tree; zone shapes live in `zone`.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

#[cfg(test)]
use iced::{Point, Size};
use iced::{Rectangle, Vector};

#[cfg(test)]
use super::pane::Panes;
#[cfg(test)]
use super::tree::{Axis, Node};

pub(crate) use zone::{
    center_rect, dist_to_pane_zone, dist_to_rect, outer_band, pane_zone, zone_strips,
};

mod zone;

/// Reference unfolded geometry used by dock differential tests.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct Geo {
    pub(crate) leaves: Panes<Rectangle>,
}

/// Per-pane openness: 1 when shown, 0 when hidden.
#[cfg(test)]
pub(crate) fn openness(shown: &Panes<bool>) -> Panes<f32> {
    shown.map(|on| if on { 1.0 } else { 0.0 })
}

/// Places `node` into `rect`; hidden subtrees collapse to nothing.
#[cfg(test)]
pub(crate) fn place(node: &Node, rect: Rectangle, p: &Panes<f32>, spacing: f32, out: &mut Geo) {
    match node {
        Node::Leaf(k) => out.leaves[*k] = rect,
        Node::Split {
            axis, ratio, a, b, ..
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
            place(a, ra, p, spacing, out);
            place(b, rb, p, spacing, out);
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
