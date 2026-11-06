//! Public-API tests of the v10 protocol DTOs.
#![expect(
    clippy::panic,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_in_result,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod bodies;
mod bootstrap;
mod common;
mod contracts;
mod header;
mod json_size;
mod kinds;
mod lint;
mod open;
mod samples;
mod secrets;
mod server_bodies;
mod sizes;
mod validate;
