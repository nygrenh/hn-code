//! Built-in and saved layouts.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::dock::{Pane, Panes, SplitId};
use crate::layouts::{builtin, default_layout, unique_name};

#[test]
fn builtins_are_valid_and_distinct() {
    let all = builtin();
    assert_eq!(all.len(), 2);
    for l in &all {
        assert!(l.is_valid(), "{}", l.name);
    }
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!(a.name, b.name);
            assert!(!a.is_current(&b.tree, &b.shown), "{} == {}", a.name, b.name);
        }
    }
}

#[test]
fn builtins_show_what_they_name() {
    let all = builtin();
    assert_eq!(
        all[0].shown,
        Panes::from([true, false, false, false, false, false])
    );
    for layout in &all {
        assert!(!layout.shown[Pane::Changes]);
        assert!(!layout.shown[Pane::Editor]);
        assert!(!layout.shown[Pane::Terminal]);
    }
}

#[test]
fn hidden_panes_are_still_in_the_tree() {
    for l in builtin().into_iter().chain([default_layout()]) {
        let mut seen = Vec::new();
        l.tree.collect(&mut seen);
        seen.sort();
        assert_eq!(seen, Pane::ALL.to_vec(), "{}", l.name);
    }
}

#[test]
fn default_layout_shows_conversation_and_queue() {
    let l = default_layout();
    assert!(l.is_valid());
    assert_eq!(
        l.shown.set().collect::<Vec<_>>(),
        vec![Pane::Conversation, Pane::Queue]
    );
}

#[test]
fn current_ignores_ratios() {
    let l = &builtin()[1];
    let mut t = l.tree.clone();
    t.set_ratio(SplitId::new(1), 0.3);
    assert!(l.is_current(&t, &l.shown));
    let mut s = l.shown;
    s[Pane::Conversation] = false;
    assert!(!l.is_current(&t, &s));
}

#[test]
fn names_stay_unique() {
    let taken = |n: &str| ["Mine", "Mine 2"].contains(&n);
    assert_eq!(unique_name("Mine", taken), "Mine 3");
    assert_eq!(unique_name("  ", taken), "Layout");
    assert_eq!(unique_name("Other", taken), "Other");
}
