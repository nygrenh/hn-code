//! The split tree and its pure operations.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::{Point, Rectangle, Size};

use super::fit::{FitOptions, fit};
use super::geom::visible;
use super::pane::{Pane, Panes};

/// Share of the target pane a docked pane takes.
pub(crate) const PANE_SHARE: f32 = 0.4;
/// Share of the whole dock a pane takes when docked to an outer edge.
pub(crate) const OUTER_SHARE: f32 = 0.3;
const NOMINAL_SPACING: f32 = 8.0;

/// Identifies one split for divider drags.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct SplitId(u32);

impl SplitId {
    /// The id with this number.
    pub(crate) const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Its number.
    pub(crate) const fn get(self) -> u32 {
        self.0
    }

    /// The id after this one.
    pub(crate) const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// Split direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Axis {
    /// Children side by side.
    Row,
    /// Children stacked.
    Col,
}

/// A side of a pane or of the dock, or the pane's centre.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Zone {
    Left,
    Right,
    Top,
    Bottom,
    Center,
}

impl Zone {
    /// Every zone.
    pub(crate) const ALL: [Self; 5] = [
        Self::Left,
        Self::Right,
        Self::Top,
        Self::Bottom,
        Self::Center,
    ];
    /// The four edges.
    pub(crate) const EDGES: [Self; 4] = [Self::Left, Self::Right, Self::Top, Self::Bottom];

    /// Split axis and whether the moved pane comes first; `Center` counts as bottom.
    const fn split(self) -> (Axis, bool) {
        match self {
            Self::Left => (Axis::Row, true),
            Self::Right => (Axis::Row, false),
            Self::Top => (Axis::Col, true),
            Self::Bottom | Self::Center => (Axis::Col, false),
        }
    }
}

/// Keyboard move direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Dir {
    Left,
    Right,
    Up,
    Down,
}

/// An arrangement without ratios, ids or nesting of same-axis splits.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Canon {
    Leaf(Pane),
    Split(Axis, Vec<Canon>),
}

/// A pane or a split of two subtrees.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Node {
    Leaf(Pane),
    Split {
        id: SplitId,
        axis: Axis,
        ratio: f32,
        a: Box<Node>,
        b: Box<Node>,
    },
}

impl Node {
    /// A split node.
    pub(crate) fn split(id: SplitId, axis: Axis, ratio: f32, a: Self, b: Self) -> Self {
        Self::Split {
            id,
            axis,
            ratio,
            a: Box::new(a),
            b: Box::new(b),
        }
    }

    /// Sets the ratio of split `target`.
    pub(crate) fn set_ratio(&mut self, target: SplitId, r: f32) {
        if let Self::Split {
            id, ratio, a, b, ..
        } = self
        {
            if *id == target {
                *ratio = r;
            } else {
                a.set_ratio(target, r);
                b.set_ratio(target, r);
            }
        }
    }

    /// The tree without `leaf`; a split left with one child collapses into it.
    pub(crate) fn remove(self, leaf: Pane) -> Option<Self> {
        match self {
            Self::Leaf(k) if k == leaf => None,
            Self::Leaf(_) => Some(self),
            Self::Split {
                id,
                axis,
                ratio,
                a,
                b,
            } => match (a.remove(leaf), b.remove(leaf)) {
                (Some(a), Some(b)) => Some(Self::split(id, axis, ratio, a, b)),
                (a, b) => a.or(b),
            },
        }
    }

    /// Splits `target`'s leaf so `leaf` sits on the `zone` side of it.
    pub(crate) fn insert(self, target: Pane, leaf: Pane, zone: Zone, new_id: SplitId) -> Self {
        match self {
            Self::Leaf(k) if k == target => {
                let (axis, leaf_first) = zone.split();
                let (a, b) = if leaf_first {
                    (leaf, target)
                } else {
                    (target, leaf)
                };
                let ratio = if leaf_first {
                    PANE_SHARE
                } else {
                    1.0 - PANE_SHARE
                };
                Self::split(new_id, axis, ratio, Self::Leaf(a), Self::Leaf(b))
            }
            Self::Leaf(_) => self,
            Self::Split {
                id,
                axis,
                ratio,
                a,
                b,
            } => Self::split(
                id,
                axis,
                ratio,
                a.insert(target, leaf, zone, new_id),
                b.insert(target, leaf, zone, new_id),
            ),
        }
    }

    /// Wraps the whole tree so `leaf` takes one outer side of it.
    pub(crate) fn wrap(self, leaf: Pane, zone: Zone, new_id: SplitId) -> Self {
        let (axis, first) = zone.split();
        if first {
            Self::split(new_id, axis, OUTER_SHARE, Self::Leaf(leaf), self)
        } else {
            Self::split(new_id, axis, 1.0 - OUTER_SHARE, self, Self::Leaf(leaf))
        }
    }

    /// Exchanges the leaves of `x` and `y`.
    pub(crate) fn swap(&mut self, x: Pane, y: Pane) {
        match self {
            Self::Leaf(k) if *k == x => *k = y,
            Self::Leaf(k) if *k == y => *k = x,
            Self::Leaf(_) => {}
            Self::Split { a, b, .. } => {
                a.swap(x, y);
                b.swap(x, y);
            }
        }
    }

    /// The visible pane nearest to `from` in a direction, judged on a nominal layout.
    pub(crate) fn neighbor(&self, from: Pane, dir: Dir, shown: &Panes<bool>) -> Option<Pane> {
        let options = FitOptions {
            shown: *shown,
            mins: Panes::default(),
            spacing: NOMINAL_SPACING,
            tab_height: 0.0,
            preferred: Panes::default(),
        };
        let nominal = Rectangle::new(Point::ORIGIN, Size::new(1000.0, 1000.0));
        let g = fit(self, nominal, &options);
        let a = g.panes[from];
        let overlap = |lo1: f32, hi1: f32, lo2: f32, hi2: f32| lo1 < hi2 && lo2 < hi1;
        let rows = |r: Rectangle| overlap(a.y, a.y + a.height, r.y, r.y + r.height);
        let cols = |r: Rectangle| overlap(a.x, a.x + a.width, r.x, r.x + r.width);
        Pane::ALL
            .into_iter()
            .filter(|&k| k != from && visible(g.panes[k]))
            .filter_map(|k| {
                let r = g.panes[k];
                let dist = match dir {
                    Dir::Left if rows(r) => a.x - (r.x + r.width),
                    Dir::Right if rows(r) => r.x - (a.x + a.width),
                    Dir::Up if cols(r) => a.y - (r.y + r.height),
                    Dir::Down if cols(r) => r.y - (a.y + a.height),
                    Dir::Left | Dir::Right | Dir::Up | Dir::Down => return None,
                };
                (dist > -1.0).then_some((k, dist))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    }

    /// Whether the tree holds every pane exactly once with unique ids and sane ratios.
    pub(crate) fn is_valid(&self) -> bool {
        fn walk(n: &Node, seen: &mut Panes<u8>, ids: &mut Vec<SplitId>) -> bool {
            match n {
                Node::Leaf(k) => {
                    seen[*k] = seen[*k].saturating_add(1);
                    seen[*k] == 1
                }
                Node::Split {
                    id, ratio, a, b, ..
                } => {
                    let fresh = !ids.contains(id);
                    ids.push(*id);
                    fresh
                        && (0.05..=0.95).contains(ratio)
                        && walk(a, seen, ids)
                        && walk(b, seen, ids)
                }
            }
        }
        let mut seen = Panes::default();
        walk(self, &mut seen, &mut Vec::new()) && seen.iter().all(|(_, c)| *c == 1)
    }

    /// The tree with every missing pane added as a root-level sibling (hidden panes, old saves).
    pub(crate) fn complete(mut self) -> Self {
        let mut present = Vec::new();
        self.collect(&mut present);
        for k in Pane::ALL.into_iter().filter(|k| !present.contains(k)) {
            let id = self.max_id().next();
            self = self.wrap(k, Zone::Right, id);
        }
        self
    }

    /// Every leaf, left to right.
    pub(crate) fn collect(&self, out: &mut Vec<Pane>) {
        match self {
            Self::Leaf(k) => out.push(*k),
            Self::Split { a, b, .. } => {
                a.collect(out);
                b.collect(out);
            }
        }
    }

    /// The highest split id in use, so new splits can take the next one.
    pub(crate) fn max_id(&self) -> SplitId {
        match self {
            Self::Leaf(_) => SplitId::new(0),
            Self::Split { id, a, b, .. } => (*id).max(a.max_id()).max(b.max_id()),
        }
    }

    /// Same panes in the same arrangement, ignoring ratios and split ids.
    pub(crate) fn same_shape(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Leaf(a), Self::Leaf(b)) => a == b,
            (
                Self::Split {
                    axis: ax,
                    a: a1,
                    b: b1,
                    ..
                },
                Self::Split {
                    axis: ay,
                    a: a2,
                    b: b2,
                    ..
                },
            ) => ax == ay && a1.same_shape(a2) && b1.same_shape(b2),
            _ => false,
        }
    }

    /// The arrangement with nested same-axis splits flattened: equal means visually the same order.
    pub(crate) fn canon(&self) -> Canon {
        match self {
            Self::Leaf(k) => Canon::Leaf(*k),
            Self::Split { axis, a, b, .. } => {
                let mut kids = Vec::new();
                for c in [a.canon(), b.canon()] {
                    match c {
                        Canon::Split(ax, inner) if ax == *axis => kids.extend(inner),
                        c @ (Canon::Leaf(_) | Canon::Split(..)) => kids.push(c),
                    }
                }
                Canon::Split(*axis, kids)
            }
        }
    }

    /// How open the subtree is: the most open of its panes.
    #[cfg(test)]
    pub(crate) fn openness(&self, p: &Panes<f32>) -> f32 {
        match self {
            Self::Leaf(k) => p[*k],
            Self::Split { a, b, .. } => a.openness(p).max(b.openness(p)),
        }
    }
}
