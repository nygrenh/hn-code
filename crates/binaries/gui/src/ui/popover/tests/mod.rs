#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::*;

const WINDOW: Size = Size::new(800.0, 600.0);
const BOX: Size = Size::new(200.0, 100.0);

fn anchor(x: f32, y: f32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(80.0, 30.0))
}

#[test]
fn centres_over_the_anchor_on_the_wanted_side() {
    let (point, side) = place(anchor(300.0, 300.0), BOX, WINDOW, Side::Above, 8.0);
    assert_eq!(side, Side::Above);
    assert_eq!(point, Point::new(240.0, 192.0));
}

#[test]
fn flips_and_shifts_to_stay_in_the_window() {
    let (point, side) = place(anchor(0.0, 10.0), BOX, WINDOW, Side::Above, 8.0);
    assert_eq!(side, Side::Below);
    assert_eq!(point, Point::new(8.0, 48.0));
    let (point, _) = place(anchor(780.0, 560.0), BOX, WINDOW, Side::Below, 8.0);
    assert!((point.x - 592.0).abs() < f32::EPSILON);
    assert!(point.y + BOX.height <= WINDOW.height);
}
