//! `SqliteMasterStore` against real SQLite files, through the public port.
#![expect(clippy::panic, reason = "test fixtures fail by panicking")]

mod attention;
mod device;
mod feed;
mod idempotency;
mod invite;
mod open;
mod profile;
mod project;
mod schema;
mod session;
mod support;
