//! Public behaviour of descriptions: goldens, properties and sampled wording.
#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a panic in a fixture is a failed test"
)]

mod golden;
mod inputs;
mod json_value;
mod late;
mod properties;
