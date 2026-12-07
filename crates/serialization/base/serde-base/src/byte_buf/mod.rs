//! Serde `with` helper for `Vec<u8>`: varint length plus raw bytes in binary
//! formats (as `serde_bytes`, S3-3 rule E5), unpadded base64url in
//! human-readable formats.
//!
//! ```
//! #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
//! struct Body(#[serde(with = "hn_code_serde_base::byte_buf")] Vec<u8>);
//!
//! # fn main() -> Result<(), hn_code_serde_base::Error> {
//! assert_eq!(hn_code_serde_base::encode(&Body(vec![7, 8]))?, [0x02, 7, 8]);
//! # Ok(())
//! # }
//! ```
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::fmt;

use serde::{Deserializer, Serializer, de::Visitor};

/// Serializes `bytes` as a byte string or, for human-readable formats, base64url.
///
/// # Errors
///
/// Returns the serializer's error unchanged.
pub fn serialize<S>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    if serializer.is_human_readable() {
        return serializer.serialize_str(&crate::base64url::encode(bytes));
    }
    serializer.serialize_bytes(bytes)
}

/// Deserializes the form written by [`serialize`].
///
/// # Errors
///
/// Returns a deserializer error for malformed base64url or a value of the
/// wrong shape.
pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
where
    D: Deserializer<'de>,
{
    if deserializer.is_human_readable() {
        return crate::text::deserialize_with(
            deserializer,
            "an unpadded base64url string",
            crate::base64url::decode,
        );
    }
    deserializer.deserialize_byte_buf(BytesVisitor)
}

struct BytesVisitor;

impl Visitor<'_> for BytesVisitor {
    type Value = Vec<u8>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a byte string")
    }

    fn visit_bytes<DeError>(self, value: &[u8]) -> Result<Self::Value, DeError>
    where
        DeError: serde::de::Error,
    {
        Ok(value.to_vec())
    }

    fn visit_byte_buf<DeError>(self, value: Vec<u8>) -> Result<Self::Value, DeError>
    where
        DeError: serde::de::Error,
    {
        Ok(value)
    }
}
