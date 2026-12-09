//! Geometry invariants and an independent exhaustive pruning oracle.
use crate::prelude::*;

use iced::{Point, Rectangle, Size};

use crate::dock::fit::{Arrangement, FitOptions, fit};
use crate::dock::geom::visible;
use crate::dock::params::Params;
use crate::dock::{Axis, Node, PANE_COUNT, Pane, Panes};

use super::{all, leaf, split};

const EPSILON: f32 = 0.001;

fn all_shown() -> Panes<bool> {
    Panes::from_fn(|_| true)
}

fn tree(leaves: &[Pane], seed: u32, next: &mut u32) -> Node {
    let count = u32::try_from(leaves.len()).expect("fixture pane count");
    if count == 1 {
        return Node::Leaf(leaves[0]);
    }
    let cut = usize::try_from(1 + seed % (count - 1)).expect("fixture split");
    *next += 1;
    let id = *next;
    let axis = if seed.is_multiple_of(2) {
        Axis::Col
    } else {
        Axis::Row
    };
    let ratio = 0.05 + (seed % 90) as f32 / 100.0;
    split(
        id,
        axis,
        ratio,
        tree(&leaves[..cut], seed.rotate_left(5).wrapping_add(29), next),
        tree(&leaves[cut..], seed.rotate_left(19).wrapping_add(193), next),
    )
}

/// Independent oracle enumerates split masks rather than combining child candidates.
fn required(node: &Node, folded: u32, options: &FitOptions) -> (Size, usize) {
    match node {
        Node::Leaf(pane) if options.shown[*pane] => (options.mins[*pane], 1),
        Node::Leaf(_) => (Size::ZERO, 0),
        Node::Split { id, axis, a, b, .. } => {
            let (left, na) = required(a, folded, options);
            let (right, nb) = required(b, folded, options);
            if na == 0 {
                return (right, nb);
            }
            if nb == 0 {
                return (left, na);
            }
            if folded & (1 << id.get()) != 0 {
                let mut leaves = Vec::new();
                node.collect(&mut leaves);
                let mut minimum = Size::ZERO;
                for leaf in leaves.into_iter().filter(|pane| options.shown[*pane]) {
                    let size = options.mins[leaf];
                    minimum.width = minimum.width.max(size.width);
                    minimum.height = minimum.height.max(size.height);
                }
                minimum.height += options.tab_height;
                return (minimum, 1);
            }
            let need = match axis {
                Axis::Row => Size::new(
                    left.width + right.width + options.spacing,
                    left.height.max(right.height),
                ),
                Axis::Col => Size::new(
                    left.width.max(right.width),
                    left.height + right.height + options.spacing,
                ),
            };
            (need, na + nb)
        }
    }
}

fn inside(area: Rectangle, bounds: Rectangle) -> bool {
    bounds.x >= area.x - EPSILON
        && bounds.y >= area.y - EPSILON
        && bounds.x + bounds.width <= area.x + area.width + EPSILON
        && bounds.y + bounds.height <= area.y + area.height + EPSILON
}

fn verify(area: Rectangle, arrangement: &Arrangement, options: &FitOptions) {
    let mut occupied = Vec::new();
    for (pane, rect) in arrangement.panes.iter() {
        let tab = arrangement.tab(pane);
        if !options.shown[pane] {
            assert!(tab.is_none() && !visible(*rect));
        } else {
            assert!(visible(*rect) || tab.is_some());
        }
        if visible(*rect) {
            assert!(inside(area, *rect));
            occupied.push(*rect);
            if tab.is_none() {
                let min = options.mins[pane];
                assert!(rect.width >= min.width - EPSILON);
                assert!(rect.height >= min.height - EPSILON);
            }
        }
    }
    for group in &arrangement.groups {
        assert!(inside(area, group.strip));
        assert!(inside(area, group.body));
        assert_eq!(group.body, arrangement.panes[group.selected]);
        for tab in &group.tabs {
            assert!(inside(group.strip, tab.bounds));
            assert!(options.shown[tab.pane]);
            assert_eq!(
                arrangement
                    .tabs()
                    .filter(|other| other.pane == tab.pane)
                    .count(),
                1
            );
            if !group.constrained {
                let min = options.mins[tab.pane];
                assert!(group.body.width >= min.width - EPSILON);
                assert!(group.body.height >= min.height - EPSILON);
            }
            if visible(tab.bounds) {
                occupied.push(tab.bounds);
            }
        }
    }
    for (index, rect) in occupied.iter().enumerate() {
        for other in occupied.iter().skip(index + 1) {
            assert!(
                rect.intersection(other)
                    .is_none_or(|r| r.width <= EPSILON || r.height <= EPSILON)
            );
        }
    }
    for handle in &arrangement.handles {
        assert!(inside(area, handle.hit));
        let axis = match handle.axis {
            Axis::Row => handle.container.width,
            Axis::Col => handle.container.height,
        };
        assert!(axis + EPSILON >= handle.first_min + handle.second_min + options.spacing);
    }
}

#[test]
fn generated_fits_preserve_membership_and_maximize_visible_regions() {
    for seed in 0..24_u32 {
        let mut order = Pane::ALL;
        order.rotate_left(usize::try_from(seed).unwrap() % PANE_COUNT);
        let mut next = 0;
        let tree = tree(&order, seed, &mut next);
        assert!(tree.is_valid());
        for mask in 0..1_u32 << PANE_COUNT {
            let shown = Panes::from_fn(|pane| mask & (1 << pane.index()) != 0);
            let options = FitOptions {
                mins: Panes::from_fn(|pane| {
                    let index = pane.index() as f32;
                    Size::new(220.0 + index * 20.0, 100.0 + index * 12.0)
                }),
                tab_height: if seed.is_multiple_of(2) { 32.0 } else { 48.0 },
                ..FitOptions::for_dock(shown, 8.0, &Params::DEFAULT)
            };
            for size in [
                Size::ZERO,
                Size::new(344.0, 520.0),
                Size::new(569.0, 450.0),
                Size::new(800.0, 600.0),
                Size::new(1280.0, 820.0),
                Size::new(2200.0, 1200.0),
            ] {
                let area = Rectangle::new(Point::new(8.0, 37.0), size);
                let before = tree.clone();
                let arrangement = fit(&tree, area, &options);
                assert_eq!(arrangement, fit(&tree, area, &options));
                assert_eq!(tree, before);
                verify(area, &arrangement, &options);
                let optimum = (0..1_u32 << (next + 1))
                    .map(|folded| required(&tree, folded, &options))
                    .filter(|(min, _)| min.width <= size.width && min.height <= size.height)
                    .map(|(_, count)| count)
                    .max()
                    .unwrap_or(0);
                if optimum > 0 {
                    assert_eq!(arrangement.handles.len() + 1, optimum);
                    assert!(arrangement.groups.iter().all(|group| !group.constrained));
                } else if shown.count() > 0 {
                    assert!(arrangement.groups[0].constrained);
                }
            }
        }
    }
}

#[test]
fn the_exact_threshold_counts_gap_and_outer_inset_once() {
    let tree = split(1, Axis::Row, 0.95, leaf(0), leaf(1));
    let shown = Panes::from_fn(|pane| pane.index() < 2);
    let options = FitOptions::for_dock(shown, 8.0, &Params::DEFAULT);
    let start = Point::new(8.0, 72.0);
    let normal = fit(
        &tree,
        Rectangle::new(start, Size::new(568.0, 350.0)),
        &options,
    );
    assert!(normal.groups.is_empty());
    assert_eq!(normal.panes[Pane::Conversation].width, 280.0);
    assert_eq!(normal.panes[Pane::Queue].x, 296.0);
    assert_eq!(normal.handles.len(), 1);
    let narrow = fit(
        &tree,
        Rectangle::new(start, Size::new(567.0, 350.0)),
        &options,
    );
    assert_eq!(narrow.groups.len(), 1);
    assert_eq!(narrow.groups[0].body.y, 104.0);
}

#[test]
fn selecting_a_tab_keeps_its_group_and_the_saved_tree() {
    let tree = split(
        1,
        Axis::Row,
        0.5,
        split(2, Axis::Row, 0.5, leaf(0), leaf(1)),
        leaf(2),
    );
    let mut options = FitOptions::for_dock(all(), 8.0, &Params::DEFAULT);
    let area = Rectangle::new(Point::ORIGIN, Size::new(600.0, 500.0));
    let first = fit(&tree, area, &options);
    assert_eq!(first.groups[0].selected, Pane::Conversation);
    options.preferred[Pane::Queue] = 4;
    let chosen = fit(&tree, area, &options);
    assert_eq!(chosen.groups[0].selected, Pane::Queue);
    assert_eq!(first.groups[0].strip, chosen.groups[0].strip);
    assert_eq!(first.groups[0].body, chosen.groups[0].body);
    assert_eq!(first.groups[0].tabs, chosen.groups[0].tabs);
    assert_eq!(first.handles, chosen.handles);
    let reopened = fit(
        &tree,
        Rectangle::new(Point::ORIGIN, Size::new(900.0, 500.0)),
        &options,
    );
    assert!(reopened.groups.is_empty());
    assert_eq!(
        reopened
            .panes
            .iter()
            .filter(|(_, area)| visible(**area))
            .count(),
        3
    );
    assert!(
        fit(
            &tree,
            area,
            &FitOptions::for_dock(all_shown(), 8.0, &Params::DEFAULT)
        )
        .groups
        .len()
            <= 1
    );
}
