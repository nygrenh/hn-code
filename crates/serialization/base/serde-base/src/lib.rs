//! hn-code's canonical binary encoding and Serde representation helpers.
//!
//! This crate pins the postcard 1.x wire format for event records and wire
//! DTOs. Postcard stays private: callers encode with [`encode`], decode with
//! [`decode`] (rejects trailing bytes) or [`decode_strict`] (also rejects
//! non-canonical input by re-encoding and comparing, S3-3 rule E11).
//!
//! Serde itself is not re-exported. DTO and record crates depend on `serde`
//! directly at their format boundary and use the `with` helpers here:
//! [`fixed_bytes`] (`[u8; N]`, lowercase hex in human-readable formats),
//! [`byte_buf`] (`Vec<u8>`, base64url-no-pad in human-readable formats) and
//! [`text`] (types with a canonical `FromStr`/`Display` text form).
//!
//! ```
//! # fn main() -> Result<(), hn_code_serde_base::Error> {
//! let bytes = hn_code_serde_base::encode(&(1_u16, true))?;
//! assert_eq!(bytes, [0x01, 0x01]);
//! let value: (u16, bool) = hn_code_serde_base::decode_strict(&bytes)?;
//! assert_eq!(value, (1, true));
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    serde_err {
        Encode,
        Decode,
        TrailingBytes { remaining: usize },
        NonCanonical,
        InvalidHex,
        InvalidBase64,
        InvalidLength { expected: usize, actual: usize }
    }
);

pub use canonical::{DecodeWith, decode, decode_strict, decode_with, encode};

pub mod base64url;
pub mod byte_buf;
mod canonical;
pub mod fixed_bytes;
pub mod hex;
pub mod text;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
