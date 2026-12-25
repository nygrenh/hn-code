//! Behaviour of the session aggregate through its public API.
#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::get_unwrap,
    clippy::panic,
    clippy::unreachable,
    clippy::assertions_on_result_states,
    clippy::unwrap_in_result,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod approvals;
mod choice;
mod completion;
mod concurrent;
mod context_root;
mod context_start;
mod context_view;
mod contracts;
mod conversions;
mod fixtures;
mod plans;
mod policy;
mod projection;
mod roots;
mod rows;
mod status;
mod summary;
mod validation;
