//! Arrangement invariants and what moves the revision.
use crate::prelude::*;

use crate::dock::{Dir, Node, Pane, Panes, Target, Zone};
use crate::layouts;

use super::Workbench;

fn workbench() -> Workbench {
    let layout = layouts::default_layout();
    Workbench::new(layout.tree, layout.shown, Vec::new(), None)
}

fn split(bench: &Workbench) -> crate::dock::SplitId {
    let Node::Split { id, .. } = bench.tree() else {
        panic!("the default layout is split");
    };
    *id
}

#[test]
fn a_hidden_restored_pane_falls_back_to_a_shown_one() {
    let layout = layouts::default_layout();
    let shown = Panes::from_fn(|pane| pane == Pane::Activity);
    let bench = Workbench::new(layout.tree, shown, Vec::new(), Some(Pane::Queue));
    assert_eq!(bench.active(), Pane::Activity);
}

#[test]
fn the_last_visible_pane_stays() {
    let mut bench = workbench();
    let shown = Panes::from_fn(|pane| pane == Pane::Conversation);
    bench.set(bench.tree().clone(), shown);
    let revision = bench.revision();
    bench.toggle(Pane::Conversation);
    assert!(bench.is_visible(Pane::Conversation));
    assert_eq!(bench.revision(), revision);
}

#[test]
fn every_saved_change_moves_the_revision() {
    let mut bench = workbench();
    let split = split(&bench);
    let changes: [&dyn Fn(&mut Workbench); 7] = [
        &|b| b.toggle(Pane::Activity),
        &|b| b.focus(Pane::Activity),
        &|b| b.activate(Pane::Conversation),
        &|b| b.move_active(Dir::Right),
        &|b| b.resize(split, 0.3),
        &|b| b.save_current(),
        &|b| assert!(b.delete_saved(0).is_some()),
    ];
    for (i, change) in changes.iter().enumerate() {
        let before = bench.revision();
        change(&mut bench);
        assert!(bench.revision() > before, "change {i}");
    }
}

#[test]
fn maximize_and_no_ops_leave_the_revision() {
    let mut bench = workbench();
    let revision = bench.revision();
    bench.toggle_maximize(Pane::Queue);
    bench.toggle(Pane::Queue);
    bench.activate(bench.active());
    bench.focus(bench.active());
    bench.release_divider();
    assert!(bench.delete_saved(9).is_none());
    assert!(!bench.restore_saved(Vec::new(), &layouts::builtin()));
    assert_eq!(bench.revision(), revision);
}

#[test]
fn new_splits_never_reuse_an_id() {
    let mut bench = workbench();
    for target in [Target::Outer(Zone::Bottom), Target::Outer(Zone::Left)] {
        bench.drop_pane(Pane::Queue, target);
        assert!(bench.tree().is_valid());
        assert!(bench.next_split() > bench.tree().max_id());
    }
    let tree = layouts::default_layout().tree;
    bench.set(tree, bench.shown());
    assert!(bench.next_split() > bench.tree().max_id());
}

#[test]
fn a_drag_lasts_until_release() {
    let mut bench = workbench();
    bench.resize(split(&bench), 0.4);
    assert!(bench.dragging());
    bench.release_divider();
    assert!(!bench.dragging());
}

#[test]
fn undo_refuses_an_arrangement_changed_since() {
    let mut bench = workbench();
    let before = bench.layout_state();
    bench.toggle(Pane::Activity);
    let after = bench.layout_state();
    bench.toggle(Pane::Queue);
    assert!(!bench.restore(before.clone(), &after));
    bench.toggle(Pane::Queue);
    assert!(bench.restore(before.clone(), &after));
    assert!(bench.matches(&before));
}
