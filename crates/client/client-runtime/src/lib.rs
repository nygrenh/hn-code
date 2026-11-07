//! Async client runtime driving client-state over transport and secure channel.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    client_runtime_err {
        Invalid { field: &'static str }
    }
);

mod error;

pub mod prelude;
pub mod re_exports;
