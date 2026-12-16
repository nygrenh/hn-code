//! A tiny seeded generator (splitmix64), so every run can be reproduced.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

#[derive(Clone, Debug)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) const fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A value in `0..bound`; 0 when `bound` is 0.
    pub(crate) fn below(&mut self, bound: u64) -> u64 {
        self.next_u64().checked_rem(bound).unwrap_or(0)
    }

    /// A value in `-1.0..=1.0`.
    pub(crate) fn noise(&mut self) -> f32 {
        f32::from(u16::try_from(self.next_u64() >> 48).unwrap_or(0)) / f32::from(u16::MAX) * 2.0
            - 1.0
    }

    /// The item whose share of the total weight the draw lands in.
    pub(crate) fn weighted<'a, T>(
        &mut self,
        items: &'a [T],
        weight: impl Fn(&T) -> u64,
    ) -> Option<&'a T> {
        let total = items.iter().map(&weight).sum();
        let mut draw = self.below(total);
        items.iter().find(|item| {
            let share = weight(item);
            if draw < share {
                return true;
            }
            draw -= share;
            false
        })
    }
}
