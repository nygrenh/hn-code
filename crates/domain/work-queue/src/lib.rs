//! Work items, lanes and scheduling (placeholder).
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    #[expect(
        unused_macros,
        reason = "the required crate-local error constructor is reserved for future fallible APIs"
    )]
    work_queue_err { InvalidItem }
);

pub mod prelude;
pub mod re_exports;
