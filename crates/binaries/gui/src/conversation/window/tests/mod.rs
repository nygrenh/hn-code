//! Window planning over pseudo-random heights.
#![expect(unused_imports, reason = "convention prelude import")]
#![expect(clippy::indexing_slicing, reason = "test assertions")]
use crate::prelude::*;

use super::plan::{Span, tops, window};

const SPAN: Span = Span {
    base: 16.0,
    spacing: 24.0,
    viewport: 600.0,
    overscan: 600.0,
};

/// A small deterministic generator; the properties need variety, not randomness.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self, below: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % below.max(1)
    }

    fn px(&mut self, below: u64) -> f32 {
        f32::from(u16::try_from(self.next(below)).unwrap_or(u16::MAX))
    }
}

fn near(found: f32, expected: f32) {
    assert!(
        (found - expected).abs() < 0.01,
        "{found} instead of {expected}"
    );
}

#[test]
fn every_turn_on_screen_and_every_pin_is_built_and_nothing_far_away() {
    let mut numbers = Numbers(7);
    for _ in 0..500 {
        let count = usize::try_from(numbers.next(60)).unwrap_or_default();
        let heights: Vec<f32> = (0..count).map(|_| 20.0 + numbers.px(2_000)).collect();
        let tops = tops(&heights, SPAN.base, SPAN.spacing);
        let total = tops[count] - SPAN.spacing + SPAN.base;
        let end = (total - SPAN.viewport).max(0.0);
        let offset = (numbers.next(4) > 0).then(|| numbers.px(60_000));
        let pin = usize::try_from(numbers.next(80)).unwrap_or_default();
        let built = window(&heights, offset, SPAN, [pin]);
        assert_eq!(built.len(), count);
        let at = offset.unwrap_or(end).min(end);
        for (index, built) in built.iter().enumerate() {
            let (top, bottom) = (tops[index], tops[index] + heights[index]);
            let on_screen = bottom > at && top < at + SPAN.viewport;
            let near = bottom > at - SPAN.overscan && top < at + SPAN.viewport + SPAN.overscan;
            if on_screen || index == pin {
                assert!(built, "turn {index} of {count} at {at}");
            }
            if !near && index != pin {
                assert!(!built, "turn {index} of {count} at {at}");
            }
        }
    }
}

#[test]
fn an_anchor_keeps_its_fraction_when_a_turn_rewraps_and_its_pixels_otherwise() {
    let anchor = super::Anchor {
        turn: client_state::re_exports::TurnId::from_bytes([1; 16]),
        delta: 100.0,
        height: 400.0,
        width: 7,
    };
    // Folded or grown at the same width.
    near(anchor.delta_at(900.0, 7), 100.0);
    near(anchor.delta_at(60.0, 7), 60.0);
    // Rewrapped, or measured for the first time.
    near(anchor.delta_at(800.0, 9), 200.0);
    // Below the turn, the distance from its end stays.
    let below = super::Anchor {
        delta: 410.0,
        ..anchor
    };
    near(below.delta_at(100.0, 9), 110.0);
}
