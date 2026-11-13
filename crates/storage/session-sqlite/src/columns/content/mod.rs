//! Column groups of content, tool arguments, diffs and joined blobs.
use crate::prelude::*;

use event_records::{ArgsContent, BlobRef, BoundedVec, Content, DiffSummary, MediaType};

use crate::error::corrupt;

use super::{blob, bounded, bytes_from, int, int_from};

/// A `*_blob` column joined with its `blobs` row.
pub(crate) struct JoinedBlob {
    pub(crate) digest: Option<Vec<u8>>,
    pub(crate) size: Option<i64>,
    pub(crate) media_type: Option<String>,
}

impl JoinedBlob {
    /// Reads the reference; a digest without its `blobs` row is corrupt.
    #[track_caller]
    pub(crate) fn into_ref(
        self,
        entity: SessionEntity,
        detail: &'static str,
    ) -> StoreResult<Option<BlobRef>> {
        let Some(digest) = self.digest else {
            return Ok(None);
        };
        let (Some(size), Some(media_type)) = (self.size, self.media_type) else {
            return Err(corrupt(entity, detail));
        };
        Ok(Some(BlobRef {
            digest: bytes_from(&digest, entity, detail)?,
            size: int_from(size, entity, detail)?,
            media_type: MediaType::new(media_type).stored(entity, detail)?,
        }))
    }
}

/// The `content_*` columns of a message or block.
pub(crate) struct ContentColumns {
    pub(crate) inline: Option<String>,
    pub(crate) blob: Option<Vec<u8>>,
    pub(crate) preview: Option<String>,
    pub(crate) len: Option<i64>,
}

impl TryFrom<Option<&Content>> for ContentColumns {
    type Error = session::Error;

    fn try_from(content: Option<&Content>) -> StoreResult<Self> {
        Ok(match content {
            None => Self {
                inline: None,
                blob: None,
                preview: None,
                len: None,
            },
            Some(Content::Inline(text)) => Self {
                inline: Some(text.as_str().to_owned()),
                blob: None,
                preview: None,
                len: Some(int(text.len() as u64, "content_len")?),
            },
            Some(Content::Blob {
                blob: stored,
                preview,
            }) => Self {
                inline: None,
                blob: Some(blob(&stored.digest)),
                preview: Some(preview.as_str().to_owned()),
                len: Some(int(stored.size, "content_len")?),
            },
        })
    }
}

/// Reads optional content from its inline text or joined blob.
#[track_caller]
pub(crate) fn content_from(
    inline: Option<String>,
    joined: JoinedBlob,
    preview: Option<String>,
    entity: SessionEntity,
) -> StoreResult<Option<Content>> {
    let stored = joined.into_ref(entity, "content_blob")?;
    match (inline, stored, preview) {
        (None, None, None) => Ok(None),
        (Some(text), None, None) => Ok(Some(Content::Inline(bounded(
            text,
            entity,
            "content_inline",
        )?))),
        (None, Some(stored), Some(preview)) => Ok(Some(Content::Blob {
            blob: stored,
            preview: bounded(preview, entity, "content_preview")?,
        })),
        _ => Err(corrupt(entity, "content")),
    }
}

/// The `args_*` columns of a tool call.
pub(crate) struct ArgsColumns {
    pub(crate) inline: Option<String>,
    pub(crate) blob: Option<Vec<u8>>,
    pub(crate) preview: Option<String>,
}

impl From<&ArgsContent> for ArgsColumns {
    fn from(args: &ArgsContent) -> Self {
        match args {
            ArgsContent::Inline(text) => Self {
                inline: Some(text.as_str().to_owned()),
                blob: None,
                preview: None,
            },
            ArgsContent::Blob {
                blob: stored,
                preview,
            } => Self {
                inline: None,
                blob: Some(blob(&stored.digest)),
                preview: Some(preview.as_str().to_owned()),
            },
        }
    }
}

/// Reads tool arguments from their inline text or joined blob.
#[track_caller]
pub(crate) fn args_from(
    inline: Option<String>,
    joined: JoinedBlob,
    preview: Option<String>,
) -> StoreResult<ArgsContent> {
    let entity = SessionEntity::ToolCall;
    let stored = joined.into_ref(entity, "args_blob")?;
    match (inline, stored, preview) {
        (Some(text), None, None) => Ok(ArgsContent::Inline(bounded(text, entity, "args_inline")?)),
        (None, Some(stored), Some(preview)) => Ok(ArgsContent::Blob {
            blob: stored,
            preview: bounded(preview, entity, "args_preview")?,
        }),
        _ => Err(corrupt(entity, "args")),
    }
}

/// The `diff_*` columns: the row keeps the blob and the counts.
pub(crate) struct DiffColumns {
    pub(crate) blob: Option<Vec<u8>>,
    pub(crate) files: Option<i64>,
    pub(crate) insertions: Option<i64>,
    pub(crate) deletions: Option<i64>,
}

impl From<Option<&DiffSummary>> for DiffColumns {
    fn from(diff: Option<&DiffSummary>) -> Self {
        Self {
            blob: diff.map(|diff| blob(&diff.blob.digest)),
            files: diff.map(|diff| i64::from(diff.files_total)),
            insertions: diff.map(|diff| i64::from(diff.insertions)),
            deletions: diff.map(|diff| i64::from(diff.deletions)),
        }
    }
}

/// Reads a diff; per-file summaries stay in the blob and the event.
#[track_caller]
pub(crate) fn diff_from(
    joined: JoinedBlob,
    files: Option<i64>,
    insertions: Option<i64>,
    deletions: Option<i64>,
    entity: SessionEntity,
) -> StoreResult<Option<DiffSummary>> {
    let Some(stored) = joined.into_ref(entity, "diff_blob")? else {
        if files.is_some() || insertions.is_some() || deletions.is_some() {
            return Err(corrupt(entity, "diff"));
        }
        return Ok(None);
    };
    let (Some(files), Some(insertions), Some(deletions)) = (files, insertions, deletions) else {
        return Err(corrupt(entity, "diff"));
    };
    Ok(Some(DiffSummary {
        blob: stored,
        files: BoundedVec::empty(),
        files_total: int_from(files, entity, "diff_files")?,
        insertions: int_from(insertions, entity, "diff_insertions")?,
        deletions: int_from(deletions, entity, "diff_deletions")?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_diff_rejects_any_stored_counts() {
        let result = diff_from(
            JoinedBlob {
                digest: None,
                size: None,
                media_type: None,
            },
            Some(1),
            None,
            None,
            SessionEntity::ToolCall,
        );
        result.expect_err("counts without a diff blob must be corrupt");
    }
}
