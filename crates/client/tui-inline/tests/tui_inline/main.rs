//! Public-API tests of the inline renderer against a vt100 emulator.
#![expect(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod calls;
mod change;
mod common;
mod composer;
mod contracts;
mod guard;
mod plans;
mod properties;
mod queue;
mod quiet;
mod scenarios;
mod summaries;
mod tools;
mod usage;
mod vt;
