//! Base64url without padding (RFC 4648 §5) for variable byte strings.
//!
//! Decoding is strict: padding, characters outside the url-safe alphabet,
//! impossible lengths and non-zero unused trailing bits are rejected, so each
//! byte string has exactly one text form.
use crate::prelude::*;

/// Encodes `bytes` as unpadded base64url.
pub fn encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let (first, second, third) = match *chunk {
            [first] => (first, 0, 0),
            [first, second] => (first, second, 0),
            [first, second, third, ..] => (first, second, third),
            [] => continue,
        };
        let group = (u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third);
        let symbols = chunk.len() + 1;
        for position in 0..symbols {
            let shift = 18 - 6 * position;
            text.push(symbol((group >> shift) & 0x3f));
        }
    }
    text
}

/// Decodes unpadded base64url.
///
/// # Errors
///
/// Returns [`ErrorKind::InvalidBase64`] for padding, a character outside the
/// url-safe alphabet, a length of `4n + 1`, or non-zero unused trailing bits.
pub fn decode(text: &str) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3 + 2);
    for chunk in text.as_bytes().chunks(4) {
        let mut group = 0_u32;
        for symbol in chunk {
            group = (group << 6) | value(*symbol)?;
        }
        match chunk.len() {
            4 => bytes.extend_from_slice(&group.to_be_bytes()[1..]),
            3 => {
                if group & 0x3 != 0 {
                    return Err(non_canonical());
                }
                bytes.extend_from_slice(&(group >> 2).to_be_bytes()[2..]);
            }
            2 => {
                if group & 0xf != 0 {
                    return Err(non_canonical());
                }
                bytes.push(((group >> 4) & 0xff) as u8);
            }
            _ => {
                return Err(serde_err!(
                    InvalidBase64,
                    "base64url text has an invalid length"
                ));
            }
        }
    }
    Ok(bytes)
}

fn symbol(value: u32) -> char {
    let value = (value & 0x3f) as u8;
    char::from(match value {
        0..=25 => b'A' + value,
        26..=51 => b'a' + value - 26,
        52..=61 => b'0' + value - 52,
        62 => b'-',
        _ => b'_',
    })
}

fn value(symbol: u8) -> Result<u32, Error> {
    let value = match symbol {
        b'A'..=b'Z' => symbol - b'A',
        b'a'..=b'z' => symbol - b'a' + 26,
        b'0'..=b'9' => symbol - b'0' + 52,
        b'-' => 62,
        b'_' => 63,
        _ => {
            return Err(serde_err!(
                InvalidBase64,
                "base64url text contains an invalid character"
            ));
        }
    };
    Ok(u32::from(value))
}

fn non_canonical() -> Error {
    serde_err!(InvalidBase64, "base64url text has non-zero trailing bits")
}
