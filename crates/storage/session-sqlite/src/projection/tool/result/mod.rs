//! The columns of a call's typed result.
use crate::prelude::*;

use event_records::{ResultContent, ToolResult};
use integrity_base::BlobDigest;

use crate::{columns::blob, error::corrupt};

use super::ENTITY;

#[derive(Debug)]
pub(super) struct Columns {
    pub(super) encoded: Option<Vec<u8>>,
    /// The digest of the blob the result names.
    pub(super) blob: Option<Vec<u8>>,
}

pub(super) fn columns(result: Option<&ToolResult>) -> StoreResult<Columns> {
    let encoded = result
        .map(serde_base::encode)
        .transpose()
        .stored(ENTITY, "result")?;
    Ok(Columns {
        encoded,
        blob: named(result).map(|digest| blob(&digest)),
    })
}

/// Decodes the columns; the digest must be that of the blob the result names.
pub(super) fn read(
    encoded: Option<&[u8]>,
    digest: Option<&[u8]>,
) -> StoreResult<Option<ToolResult>> {
    let result: Option<ToolResult> = encoded
        .map(serde_base::decode_strict)
        .transpose()
        .stored(ENTITY, "result")?;
    if let Some(result) = &result {
        result.validate().stored(ENTITY, "result")?;
    }
    if named(result.as_ref())
        .map(|digest| blob(&digest))
        .as_deref()
        != digest
    {
        return Err(corrupt(ENTITY, "result_blob"));
    }
    Ok(result)
}

fn named(result: Option<&ToolResult>) -> Option<BlobDigest> {
    match &result?.fields {
        ResultContent::Blob(blob) => Some(blob.digest),
        ResultContent::Inline(_) => None,
    }
}
