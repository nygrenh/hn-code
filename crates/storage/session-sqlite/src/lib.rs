//! SQLite adapter of the [`session::SessionStore`] and [`session::SessionDb`] ports.
//!
//! One database per session (S3-3 §3): one writer connection taking `BEGIN IMMEDIATE`
//! transactions with deferred foreign keys, and a small read pool. Row types are private
//! and convert explicitly into validated domain values, so a stored row that fails
//! validation surfaces as `Corrupt`. Port methods report [`session::Error`]; this
//! crate's [`Error`] only carries the leaf cause in its source chain.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    session_sqlite_err {
        Sqlite,
        StoredValue,
        Rejected
    }
);

pub use store::{SqliteSessionDb, SqliteSessionStore};

mod blob;
mod columns;
mod commit;
mod context;
mod error;
mod history;
mod idempotency;
mod lease;
mod load;
mod log;
mod meta;
mod projection;
mod queue;
mod rebuild;
mod state;
mod store;

pub mod prelude;
pub mod re_exports;
