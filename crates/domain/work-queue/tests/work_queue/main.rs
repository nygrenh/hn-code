//! Public API tests of `hn-code-work-queue`.
#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::assertions_on_result_states,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod contracts;
mod edits;
mod fixtures;
mod idempotency;
mod lanes;
mod policy;
mod props;
mod recovery;
mod resources;
mod restore;
mod retry;
mod scheduler;
mod state_machine;
mod steer;
mod stop;
