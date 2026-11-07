//! Inline terminal renderer for client views.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    tui_inline_err {
        Invalid { field: &'static str }
    }
);

mod error;

pub mod prelude;
pub mod re_exports;
