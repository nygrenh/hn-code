//! The real `hn-code-master` binary, alone and with the `hn-code` CLI, as subprocesses.
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod background;
mod common;
mod devices;
mod e2e;
mod invite;
mod projects;
mod reset;
mod stale;
mod tools;
