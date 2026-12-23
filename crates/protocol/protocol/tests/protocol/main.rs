//! Public-API tests of the v10 protocol DTOs.
#![expect(
    clippy::panic,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_in_result,
    reason = "test fixtures assert their setup invariants by panicking"
)]

use hn_code_protocol::test_support::{bodies, samples, server_bodies};

mod actor_fields;
mod bootstrap;
mod common;
mod contracts;
mod environment;
mod header;
mod json_size;
mod kinds;
mod lint;
mod open;
mod providers;
mod rules;
mod secrets;
mod sizes;
mod snapshot;
mod unknown_fields;
mod validate;
mod wire_snapshots;
