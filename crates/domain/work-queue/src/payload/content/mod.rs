//! Message content and attachments of turn payloads.
use crate::prelude::*;

use integrity_base::BlobDigest;

use crate::text::invalid_value;

/// Largest blob a message may reference, in bytes.
const MAX_CONTENT_BLOB_BYTES: u64 = 64 * 1024 * 1024;
/// Most attachments on one message.
const MAX_ATTACHMENTS: usize = 16;

bounded_text!(
    /// Inline message text, at most 24 576 bytes.
    InlineText,
    "content_inline",
    0,
    24_576
);

bounded_text!(
    /// The preview of blob content, at most 2048 bytes.
    ContentPreview,
    "content_preview",
    0,
    2048
);

bounded_text!(
    /// An attachment name: 1 to 255 bytes, no `/` or NUL.
    AttachmentName,
    "attachment_name",
    1,
    255,
    valid_attachment_name
);

fn valid_attachment_name(name: &str) -> bool {
    !name.contains(['/', '\0'])
}

bounded_text!(
    /// Media type of a held upload.
    UploadMediaType,
    "media_type",
    3,
    127,
    valid_media_type
);

fn valid_media_type(text: &str) -> bool {
    let Some((kind, subtype)) = text.split_once('/') else {
        return false;
    };
    let valid = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&byte))
    };
    valid(kind) && valid(subtype)
}

/// Message content: inline text or a blob with a preview.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MessageContent {
    /// Inline text.
    Inline(InlineText),
    /// Content stored as a session blob.
    Blob {
        /// The blob.
        digest: BlobDigest,
        /// A prefix of the content.
        preview: ContentPreview,
        /// The blob size in bytes.
        len: u64,
        /// The referencing upload media type.
        media_type: UploadMediaType,
    },
}

impl MessageContent {
    /// Builds inline content.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] when the text is too long.
    pub fn inline(text: impl Into<String>) -> Result<Self, Error> {
        InlineText::new(text).map(Self::Inline)
    }

    /// Builds blob content.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] when `len` exceeds the blob limit.
    pub fn blob(
        digest: BlobDigest,
        preview: ContentPreview,
        len: u64,
        media_type: UploadMediaType,
    ) -> Result<Self, Error> {
        if len > MAX_CONTENT_BLOB_BYTES {
            return Err(invalid_value("content_len"));
        }
        Ok(Self::Blob {
            digest,
            preview,
            len,
            media_type,
        })
    }
}

/// A file attached to a message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Attachment {
    /// The attached blob.
    pub digest: BlobDigest,
    /// The display name.
    pub name: AttachmentName,
    pub size: u64,
    pub media_type: UploadMediaType,
}

/// A user message: content plus at most 16 attachments.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnMessage {
    content: MessageContent,
    attachments: Vec<Attachment>,
}

impl TurnMessage {
    /// Builds a message.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] for more than 16 attachments.
    pub fn new(content: MessageContent, attachments: Vec<Attachment>) -> Result<Self, Error> {
        if attachments
            .iter()
            .any(|attachment| attachment.size > MAX_CONTENT_BLOB_BYTES)
        {
            return Err(invalid_value("attachment_size"));
        }
        if attachments.len() > MAX_ATTACHMENTS {
            return Err(invalid_value("attachments"));
        }
        Ok(Self {
            content,
            attachments,
        })
    }

    /// Returns the content.
    pub fn content(&self) -> &MessageContent {
        &self.content
    }

    /// Returns the attachments in order.
    pub fn attachments(&self) -> &[Attachment] {
        &self.attachments
    }

    /// Returns whether it says nothing: no text and no attachment.
    pub fn is_empty(&self) -> bool {
        self.attachments.is_empty()
            && matches!(&self.content, MessageContent::Inline(text) if text.as_str().is_empty())
    }

    pub(crate) fn text_bytes(&self) -> usize {
        let content = match &self.content {
            MessageContent::Inline(text) => text.as_str().len(),
            MessageContent::Blob { preview, .. } => preview.as_str().len(),
        };
        let names: usize = self
            .attachments
            .iter()
            .map(|attachment| attachment.name.as_str().len())
            .sum();
        content + names
    }
}
