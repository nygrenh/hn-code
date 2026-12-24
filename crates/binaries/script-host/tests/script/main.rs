//! Scripts run by the real helper through the master's adapter.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_in_result,
    reason = "test assertions and fixtures"
)]

mod data;
mod effects;
mod files;
mod forms;
mod lifecycle;
mod limits;
mod proposals;
mod recall;
mod shape;
mod shapes;
mod support;
mod teaching;
mod typed;
