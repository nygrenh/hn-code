//! The built-in workspace tools through the registry and their public ports.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test assertions and fixtures"
)]

mod files;
mod fixtures;
mod registry;
mod run_command;
mod search;
mod typed_results;
