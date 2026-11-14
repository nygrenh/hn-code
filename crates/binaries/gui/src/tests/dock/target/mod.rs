//! Drop targets on a frozen layout.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::{Point, Rectangle, Size};

use crate::dock::geom::{Geo, outer_band, pane_zone, place};
use crate::dock::params::Params;
use crate::dock::target::{Edges, Frozen, Hit, PREVIEW_ID, Target, apply, dist, resolve_with};
use crate::dock::tree::{OUTER_SHARE, PANE_SHARE};
use crate::dock::{Node, Pane, Panes, SplitId, Zone};

use super::{LIVE, SIZE, all, open, p, sample, shown, sorted_leaves, three_columns};

const WIDE: Size = Size {
    width: 1800.0,
    height: 1000.0,
};

pub(super) fn frozen(tree: &Node, vis: Panes<bool>, src: Pane) -> Frozen {
    Frozen::new(tree, vis, SIZE, 8.0, src, &Params::DEFAULT)
}

fn frozen_wide(tree: &Node, src: Pane) -> Frozen {
    Frozen::new(tree, all(), WIDE, 8.0, src, &Params::DEFAULT)
}

fn resolve(f: &Frozen, at: Point) -> Hit {
    resolve_with(f, at, Edges::default())
}

fn live_targets() -> Vec<Target> {
    let live = &Pane::ALL[..LIVE];
    Target::all()
        .into_iter()
        .filter(|t| !matches!(t, Target::Pane { to, .. } if !live.contains(to)))
        .collect()
}

fn next_id(t: &Node) -> SplitId {
    t.max_id().next()
}

/// Every tree reachable from the sample in up to three moves, deduplicated by shape.
fn reachable() -> Vec<Node> {
    let mut seen = vec![sample()];
    let mut frontier = vec![sample()];
    for _ in 0..3 {
        let mut next = Vec::new();
        for t in &frontier {
            for src in &Pane::ALL[..LIVE] {
                for target in live_targets() {
                    let n = apply(t, *src, target, next_id(t));
                    if !seen.iter().any(|s| s.same_shape(&n)) {
                        seen.push(n.clone());
                        next.push(n);
                    }
                }
            }
        }
        frontier = next;
    }
    seen
}

fn samples(f: &Frozen) -> impl Iterator<Item = Point> + '_ {
    (0..120_u16).flat_map(move |i| {
        (0..80_u16).map(move |j| {
            let (fi, fj) = (f32::from(i), f32::from(j));
            Point::new(
                f.dock.width * (fi + 0.3) / 120.0,
                f.dock.height * (fj + 0.7) / 80.0,
            )
        })
    })
}

#[test]
fn moves_keep_trees_valid() {
    let trees = reachable();
    assert!(trees.len() > 20, "{}", trees.len());
    for t in &trees {
        assert!(t.is_valid());
        for src in &Pane::ALL[..LIVE] {
            for target in live_targets() {
                let n = apply(t, *src, target, next_id(t));
                assert!(n.is_valid(), "{t:?} {src:?} {target:?}");
                assert_eq!(sorted_leaves(&n), Pane::ALL.to_vec());
            }
        }
    }
}

#[test]
fn no_op_moves_are_not_allowed() {
    for t in &reachable() {
        for src in &Pane::ALL[..LIVE] {
            let f = frozen(t, all(), *src);
            for target in live_targets() {
                if apply(t, *src, target, SplitId::new(99)).same_shape(t) {
                    assert!(!f.allowed(target), "{t:?} {src:?} {target:?}");
                }
            }
        }
    }
}

#[test]
fn allowed_respects_hidden_panes() {
    let t = sample();
    let two = shown([true, false, true, false, false, false]);
    let f = frozen(&t, two, p(0));
    assert!(!f.allowed(Target::Pane {
        to: p(1),
        zone: Zone::Center
    }));
    assert!(!f.allowed(Target::Pane {
        to: p(1),
        zone: Zone::Left
    }));
    assert!(f.allowed(Target::Pane {
        to: p(2),
        zone: Zone::Center
    }));
    let hidden_src = frozen(&t, two, p(1));
    assert!(live_targets().iter().all(|&x| !hidden_src.allowed(x)));
    assert!(!f.allowed(Target::Pane {
        to: p(0),
        zone: Zone::Center
    }));
    assert!(!f.allowed(Target::Outer(Zone::Center)));
}

#[test]
fn preview_equals_drop() {
    for t in &reachable() {
        for src in &Pane::ALL[..LIVE] {
            for target in live_targets() {
                let preview = apply(t, *src, target, PREVIEW_ID);
                assert!(preview.same_shape(&apply(t, *src, target, next_id(t))));
            }
        }
    }
}

#[test]
fn every_allowed_target_is_reachable() {
    for t in &reachable() {
        for src in &Pane::ALL[..LIVE] {
            let f = frozen(t, all(), *src);
            let hit: Vec<Target> = samples(&f)
                .filter_map(|pt| {
                    if let Hit::Target(x) = resolve(&f, pt) {
                        Some(x)
                    } else {
                        None
                    }
                })
                .collect();
            for target in live_targets() {
                // An edge zone on the dock boundary may sit wholly under the outer band.
                let shadowed = match target {
                    Target::Pane { to, zone } if zone != Zone::Center => {
                        let (r, d) = (f.rects[to], f.dock);
                        let on_edge = match zone {
                            Zone::Left => r.x <= d.x + 0.5,
                            Zone::Right => r.x + r.width >= d.x + d.width - 0.5,
                            Zone::Top => r.y <= d.y + 0.5,
                            Zone::Bottom | Zone::Center => r.y + r.height >= d.y + d.height - 0.5,
                        };
                        on_edge && f.allowed(Target::Outer(zone))
                    }
                    Target::Pane { .. } | Target::Outer(_) => false,
                };
                let ok =
                    f.allowed(target) == hit.contains(&target) || (shadowed && f.allowed(target));
                assert!(ok, "{t:?} src {src:?} {target:?}");
            }
        }
    }
}

#[test]
fn dist_is_zero_where_resolve_says_so() {
    let t = sample();
    for src in &Pane::ALL[..LIVE] {
        let f = frozen(&t, all(), *src);
        for pt in samples(&f) {
            if let Hit::Target(x) = resolve(&f, pt) {
                // Only a stand-in for a no-op zone lies outside its own area.
                let stand_in = matches!(x, Target::Pane { to, zone } if pane_zone(f.rects[to], pt, &f.params) != zone);
                assert!(stand_in || dist(&f, x, pt) < 1e-3);
            }
        }
    }
}

#[test]
fn resolve_is_deterministic() {
    let f = frozen(&sample(), all(), p(2));
    let g = f.clone();
    for pt in samples(&f) {
        assert_eq!(resolve(&f, pt), resolve(&f, pt));
        assert_eq!(resolve(&f, pt), resolve(&g, pt));
    }
}

#[test]
fn outer_bands_beat_panes_and_nearest_edge_wins() {
    let f = frozen(&sample(), all(), p(2));
    assert_eq!(
        resolve(&f, Point::new(2.0, 400.0)),
        Hit::Target(Target::Outer(Zone::Left))
    );
    assert_eq!(
        resolve(&f, Point::new(1198.0, 400.0)),
        Hit::Target(Target::Outer(Zone::Right))
    );
    assert_eq!(
        resolve(&f, Point::new(10.0, 3.0)),
        Hit::Target(Target::Outer(Zone::Top))
    );
    assert_eq!(resolve(&f, Point::new(-5.0, 10.0)), Hit::Free);
    // Own slot and the gap between panes keep the current target.
    assert_eq!(resolve(&f, Point::new(900.0, 600.0)), Hit::Gap);
    assert_eq!(resolve(&f, Point::new(600.0, 300.0)), Hit::Gap);
}

#[test]
fn no_op_zones_stand_in_for_the_nearest_valid_one() {
    // Pane 0 sits directly left of pane 1: Left of 1 changes nothing.
    let f = frozen_wide(&three_columns(), p(0));
    let ed = f.rects[p(1)];
    assert!(!f.allowed(Target::Pane {
        to: p(1),
        zone: Zone::Left
    }));
    let pt = Point::new(ed.x + 10.0, ed.center_y());
    assert_eq!(pane_zone(ed, pt, &f.params), Zone::Left);
    match resolve(&f, pt) {
        Hit::Target(Target::Pane { to, zone }) if to == p(1) => {
            assert!(f.allowed(Target::Pane { to, zone }));
        }
        other => panic!("{other:?}"),
    }
    let own = f.rects[p(0)];
    assert_eq!(
        resolve(&f, Point::new(own.center_x(), own.center_y())),
        Hit::Gap
    );
    assert_eq!(resolve(&f, Point::new(-3.0, 300.0)), Hit::Free);
}

#[test]
fn identical_layouts_keep_only_the_obvious_target() {
    let f = frozen_wide(&three_columns(), p(0));
    assert!(f.allowed(Target::Pane {
        to: p(1),
        zone: Zone::Center
    }));
    assert!(!f.allowed(Target::Pane {
        to: p(1),
        zone: Zone::Right
    }));
    let top = Target::Pane {
        to: p(1),
        zone: Zone::Top,
    };
    assert!(f.allowed(top));
    let ed = f.rects[p(1)];
    assert_eq!(
        resolve(&f, Point::new(ed.center_x() + 20.0, ed.y + 200.0)),
        Hit::Target(top)
    );
    let mut seen = vec![f.tree.canon()];
    for t in live_targets()
        .into_iter()
        .filter(|t| matches!(t, Target::Pane { .. }) && f.allowed(*t))
    {
        let c = apply(&f.tree, p(0), t, PREVIEW_ID).canon();
        assert!(!seen.contains(&c), "{t:?}");
        seen.push(c);
    }
}

#[test]
fn allowed_moves_keep_every_pane_at_minimum_size() {
    let prm = Params::DEFAULT;
    for size in [Size::new(1000.0, 700.0), SIZE, WIDE] {
        for t in &reachable() {
            for src in &Pane::ALL[..LIVE] {
                let f = Frozen::new(t, all(), size, 8.0, *src, &prm);
                let mut old = Geo::default();
                place(t, f.dock, &open(), 8.0, false, &mut old);
                for target in live_targets().into_iter().filter(|&x| f.allowed(x)) {
                    let mut g = Geo::default();
                    place(
                        &apply(t, *src, target, PREVIEW_ID),
                        f.dock,
                        &open(),
                        8.0,
                        false,
                        &mut g,
                    );
                    for k in &Pane::ALL[..LIVE] {
                        assert!(g.leaves[*k].width >= prm.min_w.min(old.leaves[*k].width) - 4.01);
                        assert!(g.leaves[*k].height >= prm.min_h.min(old.leaves[*k].height) - 4.01);
                    }
                }
            }
        }
    }
}

#[test]
fn docked_panes_take_consistent_shares() {
    let t = three_columns();
    let dock = Rectangle::new(Point::ORIGIN, WIDE);
    let n = apply(
        &t,
        p(0),
        Target::Pane {
            to: p(1),
            zone: Zone::Top,
        },
        SplitId::new(9),
    );
    let mut g = Geo::default();
    place(&n, dock, &open(), 0.0, false, &mut g);
    let (a, b) = (g.leaves[p(0)], g.leaves[p(1)]);
    assert!((a.height / (a.height + b.height) - PANE_SHARE).abs() < 1e-3);
    let n = apply(&t, p(2), Target::Outer(Zone::Bottom), SplitId::new(9));
    place(&n, dock, &open(), 0.0, false, &mut g);
    assert!((g.leaves[p(2)].height / WIDE.height - OUTER_SHARE).abs() < 1e-3);
}

#[test]
fn a_grab_in_the_top_band_never_flashes_it() {
    let f = frozen_wide(&three_columns(), p(0));
    let start = Point::new(f.rects[p(0)].x + 100.0, 18.0);
    let mut off = Edges::default();
    for z in Zone::EDGES {
        off.set(z, outer_band(f.dock, z, &f.params).contains(start));
    }
    assert!(off.get(Zone::Top));
    assert!(!matches!(resolve_with(&f, start, off), Hit::Target(_)));
    let ed = f.rects[p(1)];
    let mut zones = Vec::new();
    for i in 0..=40_u8 {
        let t = f32::from(i) / 40.0;
        let pt = Point::new(
            start.x + (ed.center_x() - start.x) * t,
            start.y + (ed.center_y() - start.y) * t,
        );
        if let Hit::Target(x) = resolve_with(&f, pt, off)
            && zones.last() != Some(&x)
        {
            zones.push(x);
        }
    }
    assert!(
        zones
            .iter()
            .all(|z| matches!(z, Target::Pane { to, .. } if *to == p(1))),
        "{zones:?}"
    );
    assert!(zones.len() <= 3, "{zones:?}");
}
