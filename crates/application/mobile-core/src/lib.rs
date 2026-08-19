//! Status surface for the staged mobile application.
//!
//! Tau does not yet expose a supported mobile application API. Protocol and
//! domain conversion remain owned by the supported client and replica crates.
//! This crate exists only to report that status explicitly; it must not be
//! treated as an initialized mobile client or compatibility facade.
#![forbid(unsafe_code)]

error_base::define_error!(Error, ErrorKind, mobile_core_err { Unsupported });

/// Returns the explicit status error for the staged mobile application API.
///
/// This function performs no initialization and has no side effects.
pub fn unsupported() -> Error {
    mobile_core_err!(Unsupported, "mobile application API is unsupported")
}

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    #[test]
    fn staged_surface_reports_unsupported() {
        let error = unsupported();

        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert_eq!(error.to_string(), "mobile application API is unsupported");
    }
}
