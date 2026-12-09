//! Dock engine tests, ported from the mockup.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Size;

use crate::dock::{Axis, Node, PANE_COUNT, Pane, Panes, SplitId};

mod drag;
mod fit;
mod geom;
mod spring;
mod tabs;
mod target;
mod tree;
mod widget;

/// Tests use the first three panes; the rest sit hidden in the tree.
pub(super) const LIVE: usize = 3;
pub(super) const SIZE: Size = Size {
    width: 1200.0,
    height: 800.0,
};

/// Pane `k` in persisted order.
pub(super) fn p(k: usize) -> Pane {
    Pane::ALL[k]
}

/// Visibility from flags.
pub(super) fn shown(flags: [bool; PANE_COUNT]) -> Panes<bool> {
    Panes::from(flags)
}

/// The first three panes shown.
pub(super) fn all() -> Panes<bool> {
    shown([true, true, true, false, false, false])
}

/// Openness of the first three panes.
pub(super) fn open() -> Panes<f32> {
    Panes::from([1.0, 1.0, 1.0, 0.0, 0.0, 0.0])
}

pub(super) fn leaf(k: usize) -> Node {
    Node::Leaf(p(k))
}

pub(super) fn split(id: u32, axis: Axis, ratio: f32, a: Node, b: Node) -> Node {
    Node::split(SplitId::new(id), axis, ratio, a, b)
}

/// What a three-pane tree looks like: 0 | (1 over 2).
pub(super) fn sample_base() -> Node {
    split(
        1,
        Axis::Row,
        0.5,
        leaf(0),
        split(2, Axis::Col, 0.5, leaf(1), leaf(2)),
    )
}

/// 0 | (1 over 2), with the other panes tucked in hidden.
pub(super) fn sample() -> Node {
    sample_base().complete()
}

/// 2 | 0 | 1 as one row.
pub(super) fn three_columns() -> Node {
    split(
        1,
        Axis::Row,
        1.0 / 3.0,
        leaf(2),
        split(2, Axis::Row, 0.5, leaf(0), leaf(1)),
    )
    .complete()
}

/// Sorted leaves of a tree.
pub(super) fn sorted_leaves(n: &Node) -> Vec<Pane> {
    let mut v = Vec::new();
    n.collect(&mut v);
    v.sort();
    v
}
