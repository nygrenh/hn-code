//! Diff hunker and side-by-side pairing.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::diff::DiffKind::{Add, Ctx, Del};
use crate::diff::{CONTEXT, DiffKind, DiffLine, between, hunks, locate, pairs, stats};

fn lines(spec: &[(DiffKind, &str)]) -> Vec<DiffLine> {
    spec.iter().map(|(k, t)| (*k, (*t).to_owned())).collect()
}

#[test]
fn numbers_follow_each_side() {
    let l = lines(&[(Ctx, "a"), (Del, "b"), (Add, "B"), (Add, "B2"), (Ctx, "c")]);
    let h = hunks(&l, 10);
    let r = &h[0].rows;
    assert_eq!((r[0].old, r[0].new), (Some(10), Some(10)));
    assert_eq!((r[1].old, r[1].new), (Some(11), None));
    assert_eq!((r[2].old, r[2].new), (None, Some(11)));
    assert_eq!((r[3].old, r[3].new), (None, Some(12)));
    assert_eq!((r[4].old, r[4].new), (Some(12), Some(13)));
    assert_eq!(h[0].header, "@@ -10,3 +10,4 @@");
}

#[test]
fn far_apart_changes_split_into_trimmed_hunks() {
    let mut spec = vec![(Add, "x")];
    spec.extend(std::iter::repeat_n((Ctx, "c"), 10));
    spec.push((Del, "y"));
    let l = lines(&spec);
    let h = hunks(&l, 1);
    assert_eq!(h.len(), 2);
    assert_eq!(h[0].rows.len(), 1 + CONTEXT);
    assert_eq!(h[1].rows.len(), CONTEXT + 1);
    assert_eq!(h[1].rows[0].old, Some(8));
}

#[test]
fn near_changes_share_a_hunk() {
    let l = lines(&[(Add, "x"), (Ctx, "c"), (Ctx, "c"), (Add, "y")]);
    assert_eq!(hunks(&l, 1).len(), 1);
}

#[test]
fn all_context_and_empty_inputs() {
    assert_eq!(hunks(&lines(&[(Ctx, "a")]), 1).len(), 1);
    assert!(hunks(&[], 1).is_empty());
}

#[test]
fn pure_addition_header_points_before() {
    assert_eq!(hunks(&lines(&[(Add, "x")]), 1)[0].header, "@@ -0,0 +1,1 @@");
}

#[test]
fn pairs_align_replacements_and_leave_gaps() {
    let l = lines(&[(Ctx, "a"), (Del, "b"), (Add, "B"), (Add, "B2"), (Ctx, "c")]);
    let h = hunks(&l, 1);
    let p = pairs(&h[0].rows);
    assert_eq!(p.len(), 4);
    assert!(p[1].0.is_some() && p[1].1.is_some());
    assert!(p[2].0.is_none() && p[2].1.unwrap().text == "B2");
    assert_eq!(p[3].0.unwrap().text, "c");
}

#[test]
fn pairs_handle_leading_additions() {
    let l = lines(&[(Add, "x"), (Add, "y"), (Del, "z")]);
    let h = hunks(&l, 1);
    let p = pairs(&h[0].rows);
    assert_eq!(p.len(), 3);
    assert!(p[0].0.is_none() && p[2].0.is_some() && p[2].1.is_none());
}

#[test]
fn stats_count_changes() {
    assert_eq!(
        stats(&lines(&[(Add, "a"), (Add, "b"), (Del, "c"), (Ctx, "d")])),
        (2, 1)
    );
}

#[test]
fn locate_finds_the_first_old_line() {
    assert_eq!(
        locate("one\ntwo\nthree", &lines(&[(Add, "z"), (Ctx, "three")])),
        3
    );
    assert_eq!(locate("one", &lines(&[(Ctx, "three")])), 1);
    assert_eq!(locate("one", &lines(&[(Add, "only")])), 1);
}

#[test]
fn between_keeps_two_lines_around_the_change() {
    let got = between("a\nb\nc\nd\ne\nf\ng", "a\nb\nc\nD\ne\nf\ng");
    assert_eq!(
        got,
        lines(&[
            (Ctx, "b"),
            (Ctx, "c"),
            (Del, "d"),
            (Add, "D"),
            (Ctx, "e"),
            (Ctx, "f")
        ])
    );
}

#[test]
fn between_handles_new_and_emptied_text() {
    assert_eq!(between("", "x\ny"), lines(&[(Add, "x"), (Add, "y")]));
    assert_eq!(between("x", ""), lines(&[(Del, "x")]));
    assert!(between("same", "same").iter().all(|(kind, _)| *kind == Ctx));
}
