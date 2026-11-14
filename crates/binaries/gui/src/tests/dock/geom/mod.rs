//! Placement and zone geometry.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::{Point, Rectangle, Size};

use crate::dock::Zone;
use crate::dock::geom::{
    Geo, center_rect, dist_to_pane_zone, openness, pane_zone, place, visible, zone_strips,
};
use crate::dock::params::Params;

use super::{open, p, sample, shown};

fn grid(r: Rectangle, n: u16) -> impl Iterator<Item = Point> {
    let f = f32::from(n);
    (0..n).flat_map(move |i| {
        (0..n).map(move |j| {
            let (fi, fj) = (f32::from(i), f32::from(j));
            Point::new(
                r.x + (fi + 0.37) * r.width / f,
                r.y + (fj + 0.61) * r.height / f,
            )
        })
    })
}

#[test]
fn zones_partition_every_pane() {
    let prm = Params::DEFAULT;
    let mut g = Geo::default();
    place(
        &sample(),
        Rectangle::new(Point::ORIGIN, Size::new(1200.0, 800.0)),
        &open(),
        8.0,
        false,
        &mut g,
    );
    for (_, r) in g.leaves.iter().filter(|(_, r)| visible(**r)) {
        let c = center_rect(*r, &prm);
        for pt in grid(*r, 60) {
            let z = pane_zone(*r, pt, &prm);
            assert_eq!(z == Zone::Center, c.contains(pt));
            assert!(dist_to_pane_zone(*r, z, pt, &prm) < 1e-3, "{pt:?} {z:?}");
            let others = Zone::ALL
                .iter()
                .filter(|&&o| o != z && dist_to_pane_zone(*r, o, pt, &prm) < 1e-3);
            // Only points on a diagonal belong to two zones.
            assert!(others.count() <= 1);
        }
    }
}

fn rects() -> [Rectangle; 3] {
    let at = |w, h| Rectangle::new(Point::new(10.0, 20.0), Size::new(w, h));
    [at(400.0, 1300.0), at(1300.0, 300.0), at(500.0, 500.0)]
}

#[test]
fn zones_partition_tall_and_wide_panes() {
    let prm = Params::DEFAULT;
    for r in rects() {
        for pt in grid(r, 80) {
            let z = pane_zone(r, pt, &prm);
            assert!(
                dist_to_pane_zone(r, z, pt, &prm) < 1e-3,
                "{r:?} {pt:?} {z:?}"
            );
        }
    }
}

#[test]
fn swap_square_and_edge_zones_scale_with_the_smaller_side() {
    let prm = Params::DEFAULT;
    let tall = rects()[0];
    let c = center_rect(tall, &prm);
    assert!((c.width - c.height).abs() < 1e-3 && (c.width - 0.5 * 400.0).abs() < 1e-3);
    let mid = tall.center_y();
    assert_eq!(
        pane_zone(tall, Point::new(tall.x + 60.0, mid - 300.0), &prm),
        Zone::Top
    );
    assert_eq!(
        pane_zone(tall, Point::new(tall.x + 380.0, mid + 300.0), &prm),
        Zone::Bottom
    );
    assert_eq!(
        pane_zone(tall, Point::new(tall.x + 20.0, mid + 20.0), &prm),
        Zone::Left
    );
}

#[test]
fn strips_cover_exactly_their_zone() {
    let prm = Params::DEFAULT;
    for r in rects() {
        for zone in Zone::EDGES {
            let strips = zone_strips(r, zone, &prm, 3.0);
            assert!(!strips.is_empty());
            for s in strips {
                // The strip's far end sits on the diagonal, so probe a little inside it.
                let c = Point::new(s.center_x(), s.center_y());
                let pt = match zone {
                    Zone::Left => Point::new(s.x + 0.9 * s.width, c.y),
                    Zone::Right => Point::new(s.x + 0.1 * s.width, c.y),
                    Zone::Top => Point::new(c.x, s.y + 0.9 * s.height),
                    Zone::Bottom | Zone::Center => Point::new(c.x, s.y + 0.1 * s.height),
                };
                assert!(
                    r.contains(pt) && pane_zone(r, pt, &prm) == zone,
                    "{r:?} {zone:?} {s:?}"
                );
            }
        }
    }
}

#[test]
fn strips_with_a_non_positive_step_are_empty() {
    assert!(zone_strips(rects()[2], Zone::Left, &Params::DEFAULT, 0.0).is_empty());
}

#[test]
fn hidden_pane_collapses() {
    let mut g = Geo::default();
    let vis = shown([true, false, true, false, false, false]);
    let dock = Rectangle::new(Point::ORIGIN, Size::new(1000.0, 800.0));
    place(&sample(), dock, &openness(&vis), 8.0, false, &mut g);
    assert!(!visible(g.leaves[p(1)]));
    assert!((g.leaves[p(2)].height - 800.0).abs() < 1e-3);
}
