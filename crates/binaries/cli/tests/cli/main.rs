//! The `tau` binary against an in-test master over loopback: JSON shapes,
//! exit codes and secret handling, with every wait bounded.
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod common;
mod fake;
mod history;
mod json;
mod queue_script;
mod script;
mod secrets;
mod work;
