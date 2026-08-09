#![forbid(unsafe_code)]

//! Shared storage error vocabulary and boundary types.
//!
//! Concrete adapters own their SQL schemas and database implementation
//! details; this crate deliberately does not re-export SQLx or persistence
//! rows.

error_base::define_error!(
    Error,
    ErrorKind,
    #[expect(
        unused_macros,
        reason = "the required crate-local error constructor is reserved for future fallible APIs"
    )]
    storage_err { Internal }
);

pub mod prelude;

pub mod re_exports;
