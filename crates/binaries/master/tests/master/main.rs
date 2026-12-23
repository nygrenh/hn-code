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
// Pauses masters and reads `/proc`.
#[cfg(target_os = "linux")]
mod lost;
mod projects;
mod reset;
// Reads `/proc` to see which helpers are alive.
#[cfg(target_os = "linux")]
mod script;
mod stale;
mod tools;
