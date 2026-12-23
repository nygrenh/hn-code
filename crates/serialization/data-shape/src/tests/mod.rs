//! Work bounds and sampled paths, reached with small limits.
#![expect(
    clippy::indexing_slicing,
    reason = "a panic in a fixture is a failed test"
)]
use crate::prelude::*;

use crate::budget::Limits;

mod bounds;
mod values;

/// Limits a thousandth of the real ones, so that small inputs are large.
pub(crate) fn small() -> Limits {
    Limits {
        count_bytes: 4 << 20,
        text_units: 16 << 10,
        json_bytes: 16 << 10,
        search_units: 256 << 10,
        found_rows: 64,
        found_bytes: 8 << 10,
        values: 2_000,
        count_values: 4_000,
        search_values: 2_000,
    }
}

pub(crate) fn text(input: &str, limits: Limits) -> Description {
    crate::describe::text_within(input, Mode::Full, limits, &mut || false).unwrap()
}
