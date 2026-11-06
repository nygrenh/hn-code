//! Public-API tests of the postcard codec.
#![expect(
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]

// The shared samples name the protocol crate by its package name.
extern crate protocol as tau_protocol;

// Maximal sample bodies are shared with tau-protocol's own tests.
#[path = "../../../protocol/tests/protocol/bodies.rs"]
mod bodies;
#[path = "../../../protocol/tests/protocol/samples.rs"]
mod samples;
#[path = "../../../protocol/tests/protocol/server_bodies.rs"]
mod server_bodies;

mod common;
mod contracts;
mod faults;
mod round_trip;
