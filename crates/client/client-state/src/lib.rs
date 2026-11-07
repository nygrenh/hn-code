//! Sans-I/O client core and wire-to-client-view conversion.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    client_state_err {
        Invalid { field: &'static str }
    }
);

mod error;

pub mod prelude;
pub mod re_exports;
