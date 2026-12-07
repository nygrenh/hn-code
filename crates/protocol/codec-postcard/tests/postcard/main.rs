//! Public-API tests of the postcard codec.
#![expect(
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]

// Maximal sample bodies are shared with hn-code-protocol's own tests.
use hn_code_protocol::test_support::{bodies, samples, server_bodies};

// The shared samples name the protocol crate by its package name.
extern crate protocol as hn_code_protocol;

mod common;
mod contracts;
mod faults;
mod round_trip;
