//! `SqliteClientCache` against real SQLite files, through the client-state ports.

mod cursors;
mod migration_snapshot;
mod open;
mod outbox;
mod rebuild;
mod records;
mod registry;
mod reset;
mod revoke;
mod schema;
mod support;
