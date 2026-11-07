//! SQLite adapter for the master catalog store (placeholder).
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    #[expect(
        unused_macros,
        reason = "the required crate-local error constructor is reserved for future fallible APIs"
    )]
    master_sqlite_err { Storage }
);

pub mod prelude;
pub mod re_exports;
