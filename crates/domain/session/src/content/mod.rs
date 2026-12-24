//! Inline content limits and placement (S3-1 §2.13).
use crate::prelude::*;

use event_records::{ArgsContent, AttachmentRef, BlobRef, BoundedText, BoundedVec, Content};
use integrity_base::BlobDigest;
use work_queue::{MessageContent, PlanNote, TurnMessage};

use crate::{MessageRecord, convert::record_error};

/// Largest inline message or block text in bytes.
pub const MAX_INLINE_TEXT_BYTES: usize = 24_576;
/// Largest inline tool-argument JSON in bytes.
pub const MAX_ARGS_INLINE_BYTES: usize = 16_384;
/// Largest content or argument preview in bytes.
pub const MAX_CONTENT_PREVIEW_BYTES: usize = 2048;
/// Largest tool output preview in bytes.
pub const MAX_OUTPUT_PREVIEW_BYTES: usize = 4096;

/// Where a piece of text belongs.
#[derive(Clone, Eq, PartialEq)]
pub enum ContentPlacement<T> {
    /// It fits inline.
    Inline(T),
    /// It needs a blob, written before the referencing commit; this is its preview.
    NeedsBlob {
        /// A boundary-safe prefix.
        preview: BoundedText<MAX_CONTENT_PREVIEW_BYTES>,
    },
}

impl<T> std::fmt::Debug for ContentPlacement<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Inline(_) => "Inline",
            Self::NeedsBlob { .. } => "NeedsBlob",
        })
    }
}

/// Returns the boundary-safe preview of `text`.
pub fn content_preview(text: &str) -> BoundedText<MAX_CONTENT_PREVIEW_BYTES> {
    BoundedText::truncated(text)
}

/// Places message or block text.
pub fn place_text(text: &str) -> ContentPlacement<Content> {
    match BoundedText::new(text) {
        Ok(inline) => ContentPlacement::Inline(Content::Inline(inline)),
        Err(_too_long) => ContentPlacement::NeedsBlob {
            preview: content_preview(text),
        },
    }
}

/// Places tool-argument JSON text, kept exactly as received.
pub fn place_args(json: &str) -> ContentPlacement<ArgsContent> {
    match BoundedText::new(json) {
        Ok(inline) => ContentPlacement::Inline(ArgsContent::Inline(inline)),
        Err(_too_long) => ContentPlacement::NeedsBlob {
            preview: content_preview(json),
        },
    }
}

/// A user message with its blobs resolved, ready for `UserMessage` or `SteerDelivered`.
///
/// Queue payloads hold bare digests; events need each blob's size and media type.
#[derive(Clone, Eq, PartialEq)]
pub struct ResolvedMessage {
    content: Content,
    attachments: BoundedVec<AttachmentRef, 16>,
}

debug_fields!(ResolvedMessage:);

impl ResolvedMessage {
    /// Wraps resolved parts.
    pub fn new(content: Content, attachments: BoundedVec<AttachmentRef, 16>) -> Self {
        Self {
            content,
            attachments,
        }
    }

    /// Resolves a queue payload's blobs through `lookup`, usually `SessionDb::blob`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] for an unregistered digest, and
    /// [`ErrorKind::Corrupt`] when a registered size disagrees with the payload.
    pub fn resolve(
        message: &TurnMessage,
        lookup: &dyn Fn(&BlobDigest) -> Option<BlobRef>,
    ) -> Result<Self, Error> {
        let find = |digest: &BlobDigest| {
            lookup(digest).ok_or_else(|| {
                session_err!(
                    NotFound {
                        entity: SessionEntity::Blob
                    },
                    "message names an unregistered blob"
                )
            })
        };
        let content = match message.content() {
            MessageContent::Inline(text) => {
                Content::Inline(BoundedText::new(text.as_str()).map_err(record_error)?)
            }
            MessageContent::Blob {
                digest,
                preview,
                len,
                media_type,
            } => {
                let mut blob = find(digest)?;
                if blob.size != *len {
                    return Err(session_err!(
                        Corrupt {
                            entity: SessionEntity::Blob,
                            detail: "size"
                        },
                        "registered blob size disagrees with the payload"
                    ));
                }
                blob.media_type =
                    event_records::MediaType::new(media_type.as_str()).map_err(record_error)?;
                Content::Blob {
                    blob,
                    preview: BoundedText::new(preview.as_str()).map_err(record_error)?,
                }
            }
        };
        let attachments = message
            .attachments()
            .iter()
            .map(|attachment| {
                let name = attachment.name.as_str().try_into().map_err(record_error)?;
                let mut blob = find(&attachment.digest)?;
                if blob.size != attachment.size {
                    return Err(session_err!(
                        Corrupt {
                            entity: SessionEntity::Blob,
                            detail: "size"
                        },
                        "registered blob size disagrees with attachment"
                    ));
                }
                blob.media_type = event_records::MediaType::new(attachment.media_type.as_str())
                    .map_err(record_error)?;
                Ok(AttachmentRef { blob, name })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Self {
            content,
            attachments: BoundedVec::new(attachments).map_err(record_error)?,
        })
    }

    /// Reuses a stored user message, for regenerate.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LimitExceeded`] when the record holds too many attachments.
    pub fn from_record(record: &MessageRecord) -> Result<Self, Error> {
        Ok(Self {
            content: record.content.clone(),
            attachments: BoundedVec::new(record.attachments.clone()).map_err(record_error)?,
        })
    }

    /// The message of a turn that carries out a plan: the user's note, or nothing.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LimitExceeded`] when the note is longer than an inline message.
    pub fn from_note(note: Option<&PlanNote>) -> Result<Self, Error> {
        let text = note.map_or("", PlanNote::as_str);
        Ok(Self {
            content: Content::Inline(BoundedText::new(text).map_err(record_error)?),
            attachments: BoundedVec::empty(),
        })
    }

    pub(crate) fn into_parts(self) -> (Content, BoundedVec<AttachmentRef, 16>) {
        (self.content, self.attachments)
    }
}
