//! The built-in workspace tools through the registry and their public ports.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test assertions and fixtures"
)]

mod environments;
mod files;
mod find_files;
mod fixtures;
mod prepare;
mod read_windows;
mod registry;
mod result_shapes;
mod run_command;
mod scratch;
mod search;
mod supervision;
mod typed_results;
mod writes;
