//! Master runtime: session supervisor, catalog actor, pairing and profiles.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    master_runtime_err {
        Invalid { field: &'static str }
    }
);

mod error;

pub mod prelude;
pub mod re_exports;
