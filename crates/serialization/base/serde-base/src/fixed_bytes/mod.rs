//! Serde `with` helper for `[u8; N]`: exactly `N` raw bytes in binary formats
//! (postcard tuple, S3-3 rule E5), lowercase hex in human-readable formats.
//!
//! ```
//! #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
//! struct Digest(#[serde(with = "hn_code_serde_base::fixed_bytes")] [u8; 2]);
//!
//! # fn main() -> Result<(), hn_code_serde_base::Error> {
//! assert_eq!(hn_code_serde_base::encode(&Digest([0xab, 0x01]))?, [0xab, 0x01]);
//! # Ok(())
//! # }
//! ```
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, marker::PhantomData};

use serde::{
    Deserializer, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

/// Serializes `bytes` as `N` raw bytes or, for human-readable formats, as hex.
///
/// # Errors
///
/// Returns the serializer's error unchanged.
pub fn serialize<S, const N: usize>(bytes: &[u8; N], serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    if serializer.is_human_readable() {
        return serializer.serialize_str(&crate::hex::encode(bytes));
    }
    let mut tuple = serializer.serialize_tuple(N)?;
    for byte in bytes {
        tuple.serialize_element(byte)?;
    }
    tuple.end()
}

/// Deserializes the form written by [`serialize`].
///
/// # Errors
///
/// Returns a deserializer error for a wrong length, non-lowercase hex, or a
/// value of the wrong shape.
pub fn deserialize<'de, D, const N: usize>(deserializer: D) -> Result<[u8; N], D::Error>
where
    D: Deserializer<'de>,
{
    if deserializer.is_human_readable() {
        return crate::text::deserialize_with(deserializer, "a lowercase hex string", |text| {
            crate::hex::decode_array::<N>(text)
        });
    }
    deserializer.deserialize_tuple(N, ArrayVisitor::<N>(PhantomData))
}

struct ArrayVisitor<const N: usize>(PhantomData<[u8; N]>);

impl<'de, const N: usize> Visitor<'de> for ArrayVisitor<N> {
    type Value = [u8; N];

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{N} bytes")
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut bytes = [0_u8; N];
        for (index, slot) in bytes.iter_mut().enumerate() {
            *slot = seq
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
        }
        if seq.next_element::<u8>()?.is_some() {
            return Err(de::Error::invalid_length(N + 1, &self));
        }
        Ok(bytes)
    }
}
