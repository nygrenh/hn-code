//! Scratch folder replies and refusals to view types.
use crate::prelude::*;

use event_records::re_exports::BlobDigest;
use protocol::{
    End, ErrorDetail, InvalidRequestReason, NotFoundEntity, PreconditionCurrent, ScratchChunk,
    ScratchEntryW, ScratchNameW, ScratchPage, WireBytes,
};

use crate::error::timestamp;
use crate::view::{
    ScratchChunkView, ScratchCursor, ScratchEntryView, ScratchKind, ScratchName, ScratchPageView,
    ScratchProblem, ScratchStamp,
};

pub(crate) fn page(page: ScratchPage) -> Result<ScratchPageView, Error> {
    Ok(ScratchPageView {
        entries: page
            .entries
            .into_iter()
            .map(entry)
            .collect::<Result<_, _>>()?,
        next: page.next.map(|next| ScratchCursor(next.into_vec())),
    })
}

fn entry(entry: ScratchEntryW) -> Result<ScratchEntryView, Error> {
    Ok(ScratchEntryView {
        name: match entry.form {
            ScratchNameW::Exact => ScratchName::Exact(entry.name),
            ScratchNameW::Unusable => ScratchName::Unusable(entry.name),
        },
        kind: ScratchKind::from_code(entry.kind.get()),
        is_link: entry.is_link,
        size: entry.size,
        // Any program can set this time, so one that is out of range is only not shown.
        modified: entry
            .modified_ms
            .and_then(|at| timestamp("entry.modified_ms", at).ok()),
    })
}

pub(crate) fn chunk(chunk: ScratchChunk) -> ScratchChunkView {
    ScratchChunkView {
        offset: chunk.offset,
        total_size: chunk.total_size,
        stamp: ScratchStamp(BlobDigest::from_bytes(chunk.stamp.into_bytes())),
        data: chunk.data.into_vec(),
        last: chunk.end == End::Eof,
    }
}

/// The problem of a scratch path that an RPC error tells; `None` for any other error.
pub(crate) fn problem(detail: &ErrorDetail) -> Option<ScratchProblem> {
    match detail {
        ErrorDetail::NotFound { entity } => {
            (*entity == NotFoundEntity::SCRATCH_PATH).then_some(ScratchProblem::Missing)
        }
        ErrorDetail::PreconditionFailed { current } => {
            let changed = PreconditionCurrent::from_open(current).ok()??;
            (changed == PreconditionCurrent::FileChanged).then_some(ScratchProblem::Changed)
        }
        // The folder of a project is refused under the field `repo_path`.
        ErrorDetail::InvalidRequest { field, reason } if field == "path" => Some(match *reason {
            InvalidRequestReason::PATH_NOT_FOLDER => ScratchProblem::NotFolder,
            InvalidRequestReason::PATH_IS_FOLDER => ScratchProblem::IsFolder,
            InvalidRequestReason::PATH_NOT_FILE => ScratchProblem::NotFile,
            InvalidRequestReason::PATH_OUTSIDE => ScratchProblem::Outside,
            InvalidRequestReason::PATH_NOT_UTF8 => ScratchProblem::NotUtf8,
            InvalidRequestReason::PATH_DENIED => ScratchProblem::Denied,
            _ => return None,
        }),
        _ => None,
    }
}

pub(crate) fn cursor(cursor: ScratchCursor) -> WireBytes {
    WireBytes::new(cursor.0)
}
