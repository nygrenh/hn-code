//! `SqliteMasterStore` against real SQLite files, through the public port.
#![expect(clippy::panic, reason = "test fixtures fail by panicking")]

mod attention;
mod device;
mod environment;
mod feed;
mod idempotency;
mod invite;
mod migration_snapshot;
mod open;
mod openrouter_profile;
mod openrouter_schema;
mod profile;
mod project;
mod schema;
mod server;
mod session;
mod support;
