//! Cutting delta payloads to [`MAX_DELTA_BYTES`](crate::MAX_DELTA_BYTES).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// Longest UTF-8 continuation run after a lead byte.
const MAX_CONTINUATION: usize = 3;

/// Splits `text` into pieces of at most `max` bytes, at character boundaries.
///
/// `max` must hold one character (at least 4 bytes).
pub(crate) fn text_pieces(text: &str, max: usize) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut end = max.min(rest.len());
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (piece, tail) = rest.split_at(end);
        rest = tail;
        Some(piece)
    })
}

/// Splits `bytes` into pieces of at most `max` bytes, cutting before a UTF-8
/// continuation run where one lies within reach; invalid bytes are cut anywhere.
pub(crate) fn byte_pieces(bytes: &[u8], max: usize) -> impl Iterator<Item = &[u8]> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut end = max.min(rest.len());
        if end < rest.len() {
            let back = (0..=MAX_CONTINUATION).find(|back| {
                end.checked_sub(*back)
                    .and_then(|index| rest.get(index))
                    .is_some_and(|byte| !is_continuation(*byte))
            });
            if let Some(back) = back.filter(|back| *back < end) {
                end -= back;
            }
        }
        let (piece, tail) = rest.split_at(end);
        rest = tail;
        Some(piece)
    })
}

/// Returns where an unfinished UTF-8 sequence at the end of `bytes` starts.
pub(crate) fn incomplete_tail(bytes: &[u8]) -> Option<usize> {
    let lead = (1..=bytes.len().min(MAX_CONTINUATION + 1))
        .map(|back| bytes.len() - back)
        .find(|index| {
            bytes
                .get(*index)
                .is_some_and(|byte| !is_continuation(*byte))
        })?;
    let width = bytes.get(lead).map_or(1, |byte| sequence_width(*byte));
    (lead + width > bytes.len()).then_some(lead)
}

const fn is_continuation(byte: u8) -> bool {
    byte & 0b1100_0000 == 0b1000_0000
}

const fn sequence_width(lead: u8) -> usize {
    match lead {
        0b1100_0000..=0b1101_1111 => 2,
        0b1110_0000..=0b1110_1111 => 3,
        0b1111_0000..=0b1111_0111 => 4,
        _ => 1,
    }
}
