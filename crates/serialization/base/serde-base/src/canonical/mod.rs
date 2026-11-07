use crate::prelude::*;

use serde::{Deserialize, Serialize};

/// Encodes `value` as postcard bytes.
///
/// # Errors
///
/// Returns [`ErrorKind::Encode`] when the value's `Serialize` impl fails, for
/// example on a shape postcard cannot represent. No partial output is returned.
pub fn encode<T>(value: &T) -> Result<Vec<u8>, Error>
where
    T: Serialize + ?Sized,
{
    postcard::to_allocvec(value)
        .map_err(|error| serde_err!(Encode, "failed to encode postcard value", error))
}

/// Decodes one postcard value and rejects trailing bytes.
///
/// This does not check canonical form; use [`decode_strict`] for that.
///
/// # Errors
///
/// Returns [`ErrorKind::Decode`] for malformed or truncated input and
/// [`ErrorKind::TrailingBytes`] when bytes remain after the value.
pub fn decode<'a, T>(bytes: &'a [u8]) -> Result<T, Error>
where
    T: Deserialize<'a>,
{
    let (value, rest) = postcard::take_from_bytes(bytes)
        .map_err(|error| serde_err!(Decode, "failed to decode postcard value", error))?;
    if !rest.is_empty() {
        return Err(serde_err!(
            TrailingBytes {
                remaining: rest.len()
            },
            "postcard value has trailing bytes"
        ));
    }
    Ok(value)
}

/// Caller-supplied decoding step run by [`decode_with`].
///
/// A trait rather than a closure so the step can be generic over the
/// deserializer, which keeps postcard types out of the public API.
pub trait DecodeWith<'a> {
    /// The decoded value.
    type Output;

    /// Reads one value from `deserializer`.
    ///
    /// # Errors
    ///
    /// Returns the deserializer's error for malformed input.
    fn decode<D>(self, deserializer: D) -> Result<Self::Output, D::Error>
    where
        D: serde::Deserializer<'a>;
}

/// Runs `step` on a postcard deserializer over `bytes` and returns its value
/// with the number of bytes left unread.
///
/// Unlike [`decode`] it does not reject trailing bytes; the caller decides.
///
/// # Errors
///
/// Returns [`ErrorKind::Decode`] when `step` fails or the input is malformed.
pub fn decode_with<'a, W>(bytes: &'a [u8], step: W) -> Result<(W::Output, usize), Error>
where
    W: DecodeWith<'a>,
{
    let mut deserializer = postcard::Deserializer::from_bytes(bytes);
    let value = step
        .decode(&mut deserializer)
        .map_err(|error| serde_err!(Decode, "failed to decode postcard value", error))?;
    let rest = deserializer
        .finalize()
        .map_err(|error| serde_err!(Decode, "failed to decode postcard value", error))?;
    Ok((value, rest.len()))
}

/// Decodes one postcard value, re-encodes it and requires identical bytes.
///
/// Rejects non-minimal varints and any other input whose re-encoding differs
/// (S3-3 rule E11). This is validation only; hashing uses the original bytes.
///
/// # Errors
///
/// Returns the errors of [`decode`], [`ErrorKind::Encode`] when re-encoding
/// fails, and [`ErrorKind::NonCanonical`] when the re-encoded bytes differ.
pub fn decode_strict<'a, T>(bytes: &'a [u8]) -> Result<T, Error>
where
    T: Deserialize<'a> + Serialize,
{
    let value = decode(bytes)?;
    if encode(&value)? != bytes {
        return Err(serde_err!(NonCanonical, "postcard value is not canonical"));
    }
    Ok(value)
}
