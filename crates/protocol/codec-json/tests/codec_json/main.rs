//! Public-API tests of the JSON codec and bootstrap helpers.
#![expect(
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]

// One maximal body per kind, shared with hn-code-protocol's own tests.
use hn_code_protocol::test_support::{bodies, samples, server_bodies};

// The protocol fixtures name the crate `hn_code_protocol`.
extern crate protocol as hn_code_protocol;

mod bootstrap;
mod common;
mod contracts;
mod decode;
mod escape;
mod round_trip;
