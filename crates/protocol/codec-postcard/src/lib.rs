//! Postcard codec status for Tau protocol.
//!
//! Postcard is intentionally unsupported. Tau protocol version 1 is
//! JSON-defined, and this crate remains a reserved compatibility scaffold
//! until a codec-neutral wire representation and postcard compatibility
//! policy are designed. Do not use this crate to encode or decode protocol
//! messages.

#![forbid(unsafe_code)]

error_base::define_error!(Error, ErrorKind, codec_postcard_err { Unsupported });

/// Returns the explicit status error for the reserved postcard codec.
pub fn unsupported() -> Error {
    codec_postcard_err!(Unsupported, "postcard protocol encoding is unsupported")
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, unsupported};
}

pub mod re_exports {}
