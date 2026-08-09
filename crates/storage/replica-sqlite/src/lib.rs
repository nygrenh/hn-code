#![forbid(unsafe_code)]

//! SQLite-backed replica event persistence.
//!
//! [`SqliteReplicaStore::connect`] is the supported construction path. It
//! configures every SQLite connection, applies all embedded migrations, and
//! keeps SQLx pools, rows, and migration helpers private to this adapter.

error_base::define_error!(
    Error,
    ErrorKind,
    replica_sqlite_err {
        Database,
        InvalidData,
        Conflict
    }
);

mod migration;
mod repository;
mod rows;

pub use repository::SqliteReplicaStore;

pub mod prelude {
    pub use crate::{Error, ErrorKind, SqliteReplicaStore};
}

#[cfg(test)]
mod tests;
