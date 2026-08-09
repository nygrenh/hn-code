#![forbid(unsafe_code)]

//! SQLite-backed session persistence.
//!
//! [`SqliteSessionRepository::connect`] is the supported construction path.
//! It configures every SQLite connection, applies all embedded migrations,
//! and exposes only session-domain operations; SQLx pools and rows are not
//! part of this crate's public API.

error_base::define_error!(
    Error,
    ErrorKind,
    session_sqlite_err {
        Database,
        NotFound,
        InvalidData,
        Conflict
    }
);

mod migration;
mod repository;
mod rows;

pub use repository::SqliteSessionRepository;

pub mod prelude {
    pub use crate::{Error, ErrorKind, SqliteSessionRepository};
}

#[cfg(test)]
mod tests;
