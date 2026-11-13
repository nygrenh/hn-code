//! Public-API tests of the client core, driven by a scripted master.
#![expect(
    clippy::panic,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod approvals;
mod attention;
mod catalog;
mod chain;
mod common;
mod contracts;
mod correlation;
mod handshake;
mod outbox;
mod properties;
mod secrets;
mod tool_events;
mod tools;
mod transcript;
mod unknown_kinds;
mod workspace;
