//! Dragging through tab strips uses frozen fitted geometry.
use crate::prelude::*;

use std::time::Duration;

use iced::{Point, Size};

use crate::dock::drag::{Ctx, Drag, Effect, Input};
use crate::dock::fit::FitOptions;
use crate::dock::params::Params;
use crate::dock::target::{Edges, Frozen, Hit, Target, apply, dist, resolve_with};
use crate::dock::{Axis, Node, Pane, Zone};

use super::{all, leaf, split};

const SIZE: Size = Size::new(600.0, 500.0);

fn fixture() -> Node {
    split(
        1,
        Axis::Row,
        0.5,
        split(2, Axis::Row, 0.5, leaf(0), leaf(1)),
        leaf(2),
    )
    .complete()
}

fn middle(bounds: iced::Rectangle) -> Point {
    Point::new(bounds.center_x(), bounds.center_y())
}

#[test]
fn a_tab_entry_wins_the_top_band_and_can_be_swapped() {
    let tree = fixture();
    let f = Frozen::new(&tree, all(), SIZE, 8.0, Pane::Queue, &Params::DEFAULT);
    let at = middle(f.arrangement.tab(Pane::Conversation).expect("tab").bounds);
    let target = Target::Tab {
        to: Pane::Conversation,
    };
    assert_eq!(resolve_with(&f, at, Edges::default()), Hit::Target(target));
    assert_eq!(dist(&f, target, at), 0.0);
    assert!(!f.allowed(Target::Tab { to: Pane::Queue }));
    let changed = apply(&tree, Pane::Queue, target, tree.max_id().next());
    assert!(changed.is_valid());
    assert_ne!(changed, tree);
    assert_eq!(f.preview(target).groups[0].tabs[0].pane, Pane::Queue);
}

#[test]
fn an_inactive_tab_can_be_extracted_to_a_real_tiled_slot() {
    let tree = fixture();
    let context = Ctx {
        tree: &tree,
        options: FitOptions::for_dock(all(), 8.0, &Params::DEFAULT),
        size: SIZE,
        params: &Params::DEFAULT,
    };
    let frozen = Frozen::new(&tree, all(), SIZE, 8.0, Pane::Queue, &Params::DEFAULT);
    assert!(!frozen.arrangement.pane_is_tiled(Pane::Queue));
    let tab = frozen.arrangement.tab(Pane::Queue).expect("tab").bounds;
    let drop = Target::Pane {
        to: Pane::Changes,
        zone: Zone::Bottom,
    };
    let dest = frozen.rects[Pane::Changes];
    let point = Point::new(dest.center_x(), dest.y + dest.height * 0.8);
    assert_eq!(
        resolve_with(&frozen, point, Edges::default()),
        Hit::Target(drop)
    );
    assert!(frozen.preview(drop).pane_is_tiled(Pane::Queue));

    let (drag, _) = Drag::Idle.step(Input::Press(Pane::Queue, middle(tab)), &context);
    let (drag, _) = drag.step(Input::Move(point, Duration::ZERO), &context);
    let (drag, _) = drag.step(Input::Tick(Duration::from_secs(1)), &context);
    let (_, effects) = drag.step(Input::Release, &context);
    assert!(effects.contains(&Effect::Drop {
        src: Pane::Queue,
        target: drop
    }));

    let mut changed_options = context.options;
    changed_options.tab_height += 5.0;
    assert!(!frozen.matches(&tree, &changed_options, SIZE));
    assert!(!frozen.matches(&tree, &context.options, Size::new(601.0, 500.0)));
}

#[test]
fn a_release_on_the_source_tab_does_not_commit_a_prior_snap() {
    let tree = fixture();
    let context = Ctx {
        tree: &tree,
        options: FitOptions::for_dock(all(), 8.0, &Params::DEFAULT),
        size: SIZE,
        params: &Params::DEFAULT,
    };
    let frozen = Frozen::new(&tree, all(), SIZE, 8.0, Pane::Queue, &Params::DEFAULT);
    let home = middle(frozen.arrangement.tab(Pane::Queue).expect("tab").bounds);
    let other = middle(
        frozen
            .arrangement
            .tab(Pane::Conversation)
            .expect("tab")
            .bounds,
    );
    let (drag, _) = Drag::Idle.step(Input::Press(Pane::Queue, home), &context);
    let (drag, _) = drag.step(Input::Move(other, Duration::ZERO), &context);
    let (drag, _) = drag.step(Input::Tick(Duration::from_secs(1)), &context);
    assert_eq!(
        drag.target(),
        Some(Target::Tab {
            to: Pane::Conversation
        })
    );
    let (drag, _) = drag.step(Input::Move(home, Duration::from_secs(2)), &context);
    let (_, effects) = drag.step(Input::Release, &context);
    assert!(
        effects
            .iter()
            .all(|effect| !matches!(effect, Effect::Drop { .. }))
    );
}

#[test]
fn a_constrained_strip_offers_swaps_but_no_impossible_extraction() {
    let f = Frozen::new(
        &fixture(),
        all(),
        Size::new(360.0, 220.0),
        8.0,
        Pane::Queue,
        &Params::DEFAULT,
    );
    assert!(f.allowed(Target::Tab {
        to: Pane::Conversation
    }));
    for target in Zone::EDGES {
        assert!(!f.allowed(Target::Outer(target)));
    }
}
