//! SQLite adapter of the [`catalog::MasterStore`] port.
//!
//! [`SqliteMasterStore`] owns `master.db` (S3-3 §2): one writer connection taking
//! `BEGIN IMMEDIATE` transactions and a small read pool. Row types are private and
//! convert explicitly into validated catalog types, so a stored row that fails
//! validation surfaces as `Corrupt`. Port methods report [`catalog::Error`]; this
//! crate's [`Error`] only carries the leaf cause in its source chain.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    master_sqlite_err {
        Sqlite,
        StoredValue,
        Rejected
    }
);

pub use store::SqliteMasterStore;

mod columns;
mod device;
mod environment;
mod error;
mod feed;
mod idempotency;
mod invite;
mod master;
mod page;
mod profile;
mod project;
mod server;
mod session;
mod store;

pub mod prelude;
pub mod re_exports;
