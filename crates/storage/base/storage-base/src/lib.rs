#![forbid(unsafe_code)]

//! Shared SQLite open path for hn-code storage adapters.
//!
//! [`open_sqlite`] is the only supported way to open a hn-code database. It
//! applies the required connection-local pragmas to every pooled connection,
//! checks `application_id`, runs or validates migrations, and returns a
//! [`SqliteDb`].
//!
//! Compatibility surface: [`SqliteDb::pool`] exposes the `sqlx` pool and
//! [`open_sqlite`] takes a `sqlx::migrate::Migrator`. Adapter crates need
//! both for compile-time checked `query!` macros; other crates must not
//! depend on them.

error_base::define_error!(
    Error,
    ErrorKind,
    storage_err {
        Database,
        Busy,
        Io,
        NotFound,
        SchemaMismatch,
        Misconfigured
    }
);

pub use db::{PragmaReport, SqliteDb};
pub use open::{OpenMode, open_sqlite};
pub use pragmas::{ApplicationId, Pragmas, Synchronous};

mod db;
mod error_map;
mod open;
mod pragmas;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
