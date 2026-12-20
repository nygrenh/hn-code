//! Lowercase hexadecimal text for fixed byte values (digests, fingerprints).
//!
//! Decoding is strict: only `0-9a-f` is accepted, so each value has exactly
//! one text form.
use crate::prelude::*;

/// Encodes `bytes` as lowercase hex.
pub fn encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(digit(byte >> 4));
        text.push(digit(byte & 0x0f));
    }
    text
}

/// Decodes lowercase hex into bytes.
///
/// # Errors
///
/// Returns [`ErrorKind::InvalidHex`] for an odd length or any character
/// outside `0-9a-f` (uppercase included).
pub fn decode(text: &str) -> Result<Vec<u8>, Error> {
    if !text.len().is_multiple_of(2) {
        return Err(serde_err!(InvalidHex, "hex text has an odd length"));
    }
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return Err(serde_err!(InvalidHex, "hex text has an odd length"));
    }
    pairs
        .iter()
        .map(|[high, low]| Ok((nibble(*high)? << 4) | nibble(*low)?))
        .collect()
}

/// Decodes lowercase hex into exactly `N` bytes.
///
/// # Errors
///
/// Returns [`ErrorKind::InvalidHex`] for malformed text and
/// [`ErrorKind::InvalidLength`] when it does not hold exactly `N` bytes.
pub fn decode_array<const N: usize>(text: &str) -> Result<[u8; N], Error> {
    let bytes = decode(text)?;
    let actual = bytes.len();
    bytes.try_into().map_err(|_bytes: Vec<u8>| {
        serde_err!(
            InvalidLength {
                expected: N,
                actual
            },
            "hex text has the wrong byte length"
        )
    })
}

fn digit(value: u8) -> char {
    char::from(if value < 10 {
        b'0' + value
    } else {
        b'a' + value - 10
    })
}

fn nibble(digit: u8) -> Result<u8, Error> {
    match digit {
        b'0'..=b'9' => Ok(digit - b'0'),
        b'a'..=b'f' => Ok(digit - b'a' + 10),
        _ => Err(serde_err!(InvalidHex, "hex text contains an invalid digit")),
    }
}
