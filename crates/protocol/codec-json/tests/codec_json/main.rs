//! Public-API tests of the JSON codec and bootstrap helpers.
#![expect(
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]

// The protocol fixtures name the crate `tau_protocol`.
extern crate protocol as tau_protocol;

// One maximal body per kind, shared with tau-protocol's own tests.
#[path = "../../../protocol/tests/protocol/bodies.rs"]
mod bodies;
#[path = "../../../protocol/tests/protocol/samples.rs"]
mod samples;
#[path = "../../../protocol/tests/protocol/server_bodies.rs"]
mod server_bodies;

mod bootstrap;
mod common;
mod contracts;
mod decode;
mod escape;
mod round_trip;
