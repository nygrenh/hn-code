//! `GitWorkspace` through the `Workspace` port, against temporary repositories.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test assertions and fixtures"
)]

mod control;
mod lifecycle;
mod operations;
mod support;
