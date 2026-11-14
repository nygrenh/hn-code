//! Pane springs.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::{Point, Rectangle, Size, Vector};

use crate::dock::Panes;
use crate::dock::spring::{Springs, momentum, needs_layout, spring, tick};

use super::p;

#[test]
fn spring_converges_without_overshoot() {
    for dt in [0.0_f32, 0.016, 0.05, 1.0e6] {
        for (from, to) in [(0.0_f32, 100.0_f32), (100.0, 0.0)] {
            let (mut x, mut v) = (from, 0.0);
            let mut prev = (x - to).abs();
            for _ in 0..2000 {
                spring(&mut x, &mut v, to, dt);
                assert!(x.is_finite() && v.is_finite());
                let d = (x - to).abs();
                assert!((x - to) * (from - to) >= -1e-3, "overshoot dt={dt}");
                assert!(d <= prev + 1e-3);
                prev = d;
            }
            if dt > 0.0 {
                assert!(prev < 0.05, "dt={dt} left {prev}");
            } else {
                assert_eq!(x, from);
            }
        }
    }
}

#[test]
fn tick_settles_and_pins() {
    let mut sp = Springs::default();
    let mut targets = Panes::<Rectangle>::default();
    targets[p(0)] = Rectangle::new(Point::new(100.0, 50.0), Size::new(300.0, 200.0));
    targets[p(1)] = targets[p(0)];
    let pin = Rectangle::new(Point::new(7.0, 7.0), Size::new(10.0, 10.0));
    for _ in 0..200 {
        tick(&mut sp, &targets, Some((p(1), pin)), 0.016);
    }
    assert_eq!(sp.cur[p(1)], pin);
    assert_eq!(sp.cur[p(0)], targets[p(0)]);
}

#[test]
fn momentum_keeps_only_the_useful_part() {
    let cur = Rectangle::new(Point::ORIGIN, Size::new(10.0, 10.0));
    let target = Rectangle::new(Point::new(100.0, -100.0), Size::new(10.0, 10.0));
    assert_eq!(
        momentum(cur, Vector::new(5000.0, 300.0), target),
        [1000.0, 0.0, 0.0, 0.0]
    );
}

#[test]
fn layout_is_needed_only_for_real_changes() {
    let a = Panes::<Rectangle>::default();
    let mut b = a;
    b[p(2)].x = 0.4;
    assert!(!needs_layout(&a, &b));
    b[p(2)].x = 0.6;
    assert!(needs_layout(&a, &b));
}
