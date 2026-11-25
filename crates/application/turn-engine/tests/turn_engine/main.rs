//! Turn engine behaviour against a fake provider, tool registry and actor port.
#![expect(
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod blobs;
mod context;
mod contracts;
mod deadlines;
mod errors;
mod fixtures;
mod replay;
mod rounds;
mod steer;
mod stop;
mod stubs;
mod tools;
