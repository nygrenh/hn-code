//! Encoded-size helpers (S4 R-14): bounds are on decoded values, frame fit is
//! checked on encoded bytes.
use crate::prelude::*;

use crate::header::MAX_BODY;

/// Upper bound of a string's JSON encoding: quotes plus 6 bytes (`\u00XX`)
/// per input byte.
pub const fn json_string_worst_case(bytes: usize) -> usize {
    bytes.saturating_mul(6).saturating_add(2)
}

/// Exact length of `text` as a serde_json string literal, quotes included.
///
/// `"` and `\` and `\b \f \n \r \t` take 2 bytes, other control characters
/// below 0x20 take 6 (`\u00XX`), everything else its UTF-8 length.
pub fn json_string_len(text: &str) -> usize {
    text.bytes().fold(2_usize, |len, byte| {
        len.saturating_add(match byte {
            b'"' | b'\\' | 0x08 | 0x0C | b'\n' | b'\r' | b'\t' => 2,
            0x00..=0x1F => 6,
            _ => 1,
        })
    })
}

/// The longest suffix of `text`, on a char boundary, whose JSON string
/// encoding (quotes included) is at most `budget` bytes. Trims snapshot tails
/// by encoded size rather than decoded length.
pub fn json_fit_suffix(text: &str, budget: usize) -> &str {
    let mut used = 2_usize;
    let mut start = text.len();
    let mut buffer = [0_u8; 4];
    for (index, character) in text.char_indices().rev() {
        let cost = json_string_len(character.encode_utf8(&mut buffer)).saturating_sub(2);
        if used.saturating_add(cost) > budget {
            break;
        }
        used = used.saturating_add(cost);
        start = index;
    }
    text.get(start..).unwrap_or_default()
}

/// Checks that an encoded body of `len` bytes fits `max_body` and [`MAX_BODY`].
///
/// # Errors
///
/// Returns [`ErrorKind::Oversize`] with the effective limit.
pub fn check_frame_fit(len: usize, max_body: usize) -> Result<(), Error> {
    let limit = max_body.min(MAX_BODY);
    if len > limit {
        return Err(protocol_err!(
            Oversize { limit, actual: len },
            "encoded body does not fit the frame"
        ));
    }
    Ok(())
}
