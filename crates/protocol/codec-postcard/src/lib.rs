//! Postcard codec status for Tau protocol.
//!
//! Postcard is intentionally unsupported. Tau protocol version 4 is
//! JSON-defined, and this crate remains a reserved compatibility scaffold
//! until a codec-neutral wire representation and postcard compatibility
//! policy are designed. It defines no codec type, consumes no input, and emits
//! no bytes. Do not use this crate to encode or decode protocol messages.

#![forbid(unsafe_code)]

error_base::define_error!(Error, ErrorKind, codec_postcard_err { Unsupported });

/// Returns the explicit status error for the reserved Postcard codec.
///
/// The status is independent of protocol version. This function consumes no
/// input, emits no bytes, and has no side effects.
pub fn unsupported() -> Error {
    codec_postcard_err!(Unsupported, "postcard protocol encoding is unsupported")
}

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    #[test]
    fn reserved_codec_reports_unsupported() {
        let error = unsupported();

        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert_eq!(
            error.to_string(),
            "postcard protocol encoding is unsupported"
        );
    }
}
