//! Mobile-facing application facade.
//!
//! The product surface is intentionally staged; protocol/domain conversion
//! remains owned by the supported client and replica crates.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    #[expect(
        unused_macros,
        reason = "the required crate-local error constructor is reserved for future fallible APIs"
    )]
    mobile_core_err { Internal }
);

pub mod prelude;
pub mod re_exports;
