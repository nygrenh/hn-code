//! Per-connection protocol server and wire-to-domain conversion (server side).
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    master_endpoint_err {
        Invalid { field: &'static str }
    }
);

mod error;

pub mod prelude;
pub mod re_exports;
