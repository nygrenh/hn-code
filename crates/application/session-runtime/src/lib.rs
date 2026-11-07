//! Per-session actor, scheduler driving, approvals and recovery.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    session_runtime_err {
        Invalid { field: &'static str }
    }
);

mod error;

pub mod prelude;
pub mod re_exports;
