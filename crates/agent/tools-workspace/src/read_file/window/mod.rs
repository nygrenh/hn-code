//! Byte windows of a file: UTF-8 boundaries, lossy decoding and NUL rejection.
use crate::prelude::*;

/// Most bytes a UTF-8 code point spans beyond its lead byte.
pub(super) const MAX_AHEAD: u64 = 3;

/// The text of one byte window and how many raw bytes it consumed.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Decoded {
    pub(super) text: String,
    pub(super) consumed: usize,
    pub(super) lossy: bool,
}

/// Rejects binary content, naming the first NUL's file offset.
pub(super) fn reject_nul(bytes: &[u8], offset: u64) -> Result<(), Error> {
    match bytes.iter().position(|byte| *byte == 0) {
        None => Ok(()),
        Some(at) => {
            let message = format!(
                "file is binary, not text: NUL byte at offset {}",
                offset.saturating_add(at as u64)
            );
            Err(tools_workspace_err!(NotText, message))
        }
    }
}

/// Length of a trailing, valid-so-far UTF-8 sequence that `bytes` cuts short; 0 if none.
pub(super) fn incomplete_tail(bytes: &[u8]) -> usize {
    let Some(last) = bytes.utf8_chunks().last() else {
        return 0;
    };
    let invalid = last.invalid();
    let cut_short = std::str::from_utf8(invalid)
        .err()
        .is_some_and(|error| error.valid_up_to() == 0 && error.error_len().is_none());
    if cut_short { invalid.len() } else { 0 }
}

/// Decodes `head`, the window of the file, given `ahead`, up to [`MAX_AHEAD`] bytes that follow it.
///
/// A valid code point cut by the window end is left for the next window. Invalid
/// bytes are replaced and flagged, and never block progress.
///
/// # Errors
///
/// [`ErrorKind::TooLarge`] when the window holds only part of one valid code point.
pub(super) fn decode(head: &[u8], ahead: &[u8], limit: u64) -> Result<Decoded, Error> {
    if head.is_empty() {
        return Ok(Decoded {
            text: String::new(),
            consumed: 0,
            lossy: false,
        });
    }
    let tail = incomplete_tail(head);
    let mut keep = head.len();
    if tail > 0 {
        let start = head.len() - tail;
        let tail_bytes = head.get(start..).unwrap_or_default();
        let width = head.get(start).copied().map_or(1, width);
        let missing = width.saturating_sub(tail).min(ahead.len());
        let mut whole = tail_bytes.to_vec();
        whole.extend_from_slice(ahead.get(..missing).unwrap_or_default());
        if std::str::from_utf8(&whole).is_ok() {
            keep = start;
        }
    }
    if keep == 0 {
        let message = format!("a UTF-8 character does not fit in a limit of {limit} bytes");
        return Err(tools_workspace_err!(TooLarge, message));
    }
    let kept = head.get(..keep).unwrap_or_default();
    let text = String::from_utf8_lossy(kept);
    let lossy = matches!(text, std::borrow::Cow::Owned(_));
    Ok(Decoded {
        text: text.into_owned(),
        consumed: keep,
        lossy,
    })
}

/// Bytes of the code point a lead byte starts; 1 for anything else.
const fn width(lead: u8) -> usize {
    match lead {
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    }
}
