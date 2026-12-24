//! The text of user messages.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::num::NonZeroU32;

use session::{MessageRecord, re_exports::Content};

use super::{MAX_USER_TEXT_BYTES, truncated};
use crate::context::{BlobTexts, byte_count};

/// The user's text, with a loaded blob up to [`MAX_USER_TEXT_BYTES`], cut to `keep` bytes.
pub(in crate::context) fn user_text(
    content: &Content,
    texts: &BlobTexts,
    keep: Option<NonZeroU32>,
) -> String {
    let (text, size, complete) = match content {
        Content::Inline(text) => (text.as_str(), byte_count(text.len()), true),
        Content::Blob { blob, preview } => match texts.get(blob.digest) {
            Some((text, complete)) => (text, blob.size, complete),
            None => (preview.as_str(), blob.size, false),
        },
    };
    let keep = keep.map_or(MAX_USER_TEXT_BYTES, |keep| {
        usize::try_from(keep.get()).unwrap_or(usize::MAX)
    });
    let end = text.floor_char_boundary(text.len().min(keep).min(MAX_USER_TEXT_BYTES));
    if complete && end == text.len() {
        text.to_owned()
    } else {
        truncated(text.get(..end).unwrap_or_default(), size)
    }
}

/// A user message with its attachments named; empty when it has neither.
pub(in crate::context) fn message_text(
    message: &MessageRecord,
    texts: &BlobTexts,
    keep: Option<NonZeroU32>,
) -> String {
    let mut text = user_text(&message.content, texts, keep);
    for attachment in &message.attachments {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!(
            "[attachment: {}, {} bytes]",
            attachment.name.as_str(),
            attachment.blob.size
        ));
    }
    text
}
