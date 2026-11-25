//! `WireEvent` to verified record, and record values to view values.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_log::{EncodedRecord, EventHash, EventSeq, verify_claimed};
use event_records::re_exports::PicoUsd;
use event_records::{
    Actor as RecordActor, ArgsContent, AttachmentRef, BlobRef, Content, DiffSummary, Usage,
};
use protocol::WireEvent;

use crate::view::{
    Actor, AttachmentView, BlobRefView, ContentView, CostView, DiffFileView, DiffSummaryView,
    FileChange, IntegrityFailure, IntegrityFault, UsageView,
};

/// Decodes the record strictly and checks the redundant `seq` and `hash` copies.
pub(crate) fn verified_record(event: WireEvent) -> Result<EncodedRecord, IntegrityFailure> {
    let WireEvent { seq, hash, record } = event;
    let failure = |fault| IntegrityFailure { seq, fault };
    let record = EncodedRecord::decode_strict(record.into_vec())
        .map_err(|_error| failure(IntegrityFault::InvalidRecord))?;
    let claimed = EventSeq::new(seq).map_err(|_error| failure(IntegrityFault::ClaimedMismatch))?;
    verify_claimed(&record, claimed, EventHash::from_bytes(hash.into_bytes()))
        .map_err(|_error| failure(IntegrityFault::ClaimedMismatch))?;
    Ok(record)
}

/// The semantic fault of a chain verification error.
pub(crate) fn fault_of(error: &event_log::Error) -> IntegrityFault {
    match error.kind() {
        event_log::ErrorKind::SequenceBreak { expected, actual } => {
            IntegrityFault::SequenceBreak { expected, actual }
        }
        event_log::ErrorKind::SessionMismatch { .. } => IntegrityFault::SessionMismatch,
        event_log::ErrorKind::PrevHashMismatch { .. } => IntegrityFault::PrevHashMismatch,
        event_log::ErrorKind::InvalidGenesis | event_log::ErrorKind::MisplacedGenesis { .. } => {
            IntegrityFault::InvalidGenesis
        }
        event_log::ErrorKind::HashMismatch { .. } => IntegrityFault::ClaimedMismatch,
        _ => IntegrityFault::InvalidRecord,
    }
}

pub(crate) const fn actor_view(actor: RecordActor) -> Actor {
    match actor {
        RecordActor::Device(device) => Actor::Device(device),
        RecordActor::Master => Actor::Master,
    }
}

pub(crate) fn args_view(args: ArgsContent) -> ContentView {
    match args {
        ArgsContent::Inline(text) => ContentView::Inline(text.into_string()),
        ArgsContent::Blob { blob, preview } => ContentView::Blob {
            blob: blob_view(blob),
            preview: preview.into_string(),
        },
    }
}

pub(crate) fn diff_view(diff: DiffSummary) -> DiffSummaryView {
    DiffSummaryView {
        blob: blob_view(diff.blob),
        files: diff
            .files
            .into_vec()
            .into_iter()
            .map(|file| DiffFileView {
                path: file.path.into_string(),
                change: FileChange::from_code(file.change.code()),
                insertions: file.insertions,
                deletions: file.deletions,
            })
            .collect(),
        files_total: diff.files_total,
        insertions: diff.insertions,
        deletions: diff.deletions,
    }
}

pub(crate) fn blob_view(blob: BlobRef) -> BlobRefView {
    BlobRefView {
        digest: blob.digest,
        size: blob.size,
        media_type: blob.media_type.as_str().to_owned(),
    }
}

pub(crate) fn content_view(content: Content) -> ContentView {
    match content {
        Content::Inline(text) => ContentView::Inline(text.into_string()),
        Content::Blob { blob, preview } => ContentView::Blob {
            blob: blob_view(blob),
            preview: preview.into_string(),
        },
    }
}

pub(crate) fn attachment_view(attachment: &AttachmentRef) -> AttachmentView {
    AttachmentView {
        name: attachment.name.as_str().to_owned(),
        blob: blob_view(attachment.blob.clone()),
    }
}

pub(crate) fn usage_view(usage: Usage) -> UsageView {
    let cost = |amount: Option<PicoUsd>| amount.map(|amount| CostView::from_pico(amount.as_pico()));
    UsageView {
        input: usage.input,
        output: usage.output,
        reasoning: usage.reasoning,
        cache_read: usage.cache_read,
        cache_write: usage.cache_write,
        cost: cost(usage.cost),
        upstream_cost: cost(usage.upstream_cost),
    }
}
