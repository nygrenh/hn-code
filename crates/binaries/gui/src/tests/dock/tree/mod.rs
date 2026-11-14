//! Split tree operations.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::dock::{Axis, Dir, Pane, SplitId, Zone};

use super::{all, leaf, p, sample, sample_base, shown, sorted_leaves, split};

#[test]
fn swap_is_an_involution() {
    let t = sample();
    for x in Pane::ALL {
        for y in Pane::ALL {
            let mut u = t.clone();
            u.swap(x, y);
            u.swap(x, y);
            assert_eq!(u, t);
        }
    }
}

#[test]
fn remove_then_insert_keeps_the_others() {
    let t = sample();
    for src in Pane::ALL {
        let rest = t.clone().remove(src).unwrap();
        let expect: Vec<Pane> = Pane::ALL.into_iter().filter(|&k| k != src).collect();
        assert_eq!(sorted_leaves(&rest), expect);
        for to in expect.iter().copied() {
            for z in Zone::EDGES {
                let n = rest.clone().insert(to, src, z, SplitId::new(9));
                assert!(n.is_valid());
                assert_eq!(sorted_leaves(&n), Pane::ALL.to_vec());
            }
        }
    }
}

#[test]
fn complete_adds_only_missing_panes() {
    let old = sample_base();
    assert!(!old.is_valid());
    let full = old.complete();
    assert!(full.is_valid());
    assert!(full.same_shape(&sample()));
    assert_eq!(full.clone().complete(), full);
}

#[test]
fn validity_rejects_bad_trees() {
    assert!(sample().is_valid());
    assert!(!leaf(0).is_valid());
    let mut t = sample();
    t.set_ratio(SplitId::new(1), 0.99);
    assert!(!t.is_valid());
    assert!(!split(1, Axis::Row, 0.5, leaf(0), leaf(0)).is_valid());
}

#[test]
fn validity_rejects_duplicate_split_ids() {
    let t = split(
        1,
        Axis::Row,
        0.5,
        leaf(0),
        split(1, Axis::Col, 0.5, leaf(1), leaf(2)),
    )
    .complete();
    assert!(!t.is_valid());
}

#[test]
fn neighbor_follows_the_layout() {
    let t = sample();
    assert_eq!(t.neighbor(p(0), Dir::Right, &all()), Some(p(1)));
    assert_eq!(t.neighbor(p(1), Dir::Down, &all()), Some(p(2)));
    assert_eq!(t.neighbor(p(1), Dir::Left, &all()), Some(p(0)));
    assert_eq!(t.neighbor(p(0), Dir::Left, &all()), None);
    let two = shown([true, false, true, false, false, false]);
    assert_eq!(t.neighbor(p(0), Dir::Right, &two), Some(p(2)));
}

#[test]
fn canon_flattens_same_axis_nesting() {
    let a = split(
        1,
        Axis::Row,
        0.5,
        leaf(0),
        split(2, Axis::Row, 0.5, leaf(1), leaf(2)),
    );
    let b = split(
        3,
        Axis::Row,
        0.3,
        split(4, Axis::Row, 0.5, leaf(0), leaf(1)),
        leaf(2),
    );
    assert_eq!(a.canon(), b.canon());
    assert!(!a.same_shape(&b));
}
