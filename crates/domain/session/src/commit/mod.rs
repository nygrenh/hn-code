//! One session transaction, composed and checked (S3-3 §3.5).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_log::ChainHead;
use event_records::{EncodedRecord, EventSeq, MediaType};
use id_base::{AttemptId, ItemId, TurnId};
use integrity_base::BlobDigest;
use time_base::Timestamp;
use work_queue::{ExecutionAttempt, QueueMutation, StateKind};

use crate::{IdempotencyRecord, ProjectionDelta, Session, SessionSummary};

pub use builder::CommitBuilder;

mod builder;
mod check;

/// One event to append, with its encoded bytes and the extracted `turn_id` column.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewEvent {
    /// The exact bytes to store and hash.
    pub record: EncodedRecord,
    /// The `events.turn_id` column.
    pub turn_id: Option<TurnId>,
}

/// One queue change, with the event anchors of its row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueWrite {
    /// The new row and feed entry.
    pub mutation: QueueMutation,
    /// `work_items.claim_seq`, set by this change.
    pub claim_seq: Option<EventSeq>,
    /// `work_items.terminal_seq`, set by this change.
    pub terminal_seq: Option<EventSeq>,
}

/// One `stop_targets` row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StopTargetRecord {
    /// The Stop row.
    pub stop_item: ItemId,
    /// The target.
    pub target_item: ItemId,
    /// Its state before.
    pub prior: StateKind,
    /// Its state after.
    pub result: StateKind,
}

/// One `execution_attempts` change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttemptChange {
    /// Inserts the row as `started`.
    Started {
        /// The row.
        attempt: ExecutionAttempt,
        /// `started_at`.
        at: Timestamp,
    },
    /// Sets the row `finished`.
    Finished {
        /// The attempt.
        id: AttemptId,
        /// `finished_at`.
        at: Timestamp,
    },
}

/// A `blobs` row, inserted if absent. The file is durable before this commits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlobRegistration {
    /// The digest.
    pub digest: BlobDigest,
    /// The size.
    pub size: u64,
    /// The media type.
    pub media_type: MediaType,
    /// `created_at`.
    pub at: Timestamp,
}

/// What keeps a blob alive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlobHolder {
    /// Permanently, an event.
    Event(EventSeq),
    /// Until replaced, a queued item's payload.
    Item(ItemId),
}

/// One `blob_refs` row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlobHold {
    /// The blob.
    pub digest: BlobDigest,
    /// The holder.
    pub holder: BlobHolder,
}

/// Everything one transaction writes. Only [`CommitBuilder`] makes one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionCommit {
    pub(crate) expected_head: Option<ChainHead>,
    pub(crate) events: Vec<NewEvent>,
    pub(crate) projection: ProjectionDelta,
    pub(crate) queue: Vec<QueueWrite>,
    pub(crate) stop_targets: Vec<StopTargetRecord>,
    pub(crate) attempts: Vec<AttemptChange>,
    pub(crate) blobs: Vec<BlobRegistration>,
    pub(crate) blob_holds: Vec<BlobHold>,
    pub(crate) blob_releases: Vec<BlobHold>,
    pub(crate) idempotency: Option<IdempotencyRecord>,
    pub(crate) summary: SessionSummary,
}

impl SessionCommit {
    /// Returns the head the log must still have; `None` only for genesis.
    pub const fn expected_head(&self) -> Option<&ChainHead> {
        self.expected_head.as_ref()
    }

    /// Returns the events in order.
    pub fn events(&self) -> &[NewEvent] {
        &self.events
    }

    /// Returns the merged projection changes in order.
    pub const fn projection(&self) -> &ProjectionDelta {
        &self.projection
    }

    /// Returns the queue changes in order. Payload, resource and feed rows derive from them.
    pub fn queue(&self) -> &[QueueWrite] {
        &self.queue
    }

    /// Returns the `stop_targets` rows.
    pub fn stop_targets(&self) -> &[StopTargetRecord] {
        &self.stop_targets
    }

    /// Returns the `execution_attempts` changes.
    pub fn attempts(&self) -> &[AttemptChange] {
        &self.attempts
    }

    /// Returns the `blobs` rows to insert if absent.
    pub fn blobs(&self) -> &[BlobRegistration] {
        &self.blobs
    }

    /// Returns the `blob_refs` rows to insert.
    pub fn blob_holds(&self) -> &[BlobHold] {
        &self.blob_holds
    }

    /// Returns the item-held `blob_refs` rows to delete.
    pub fn blob_releases(&self) -> &[BlobHold] {
        &self.blob_releases
    }

    /// Returns the idempotency row.
    pub const fn idempotency(&self) -> Option<&IdempotencyRecord> {
        self.idempotency.as_ref()
    }

    /// Returns the `session_state` image after this commit.
    pub const fn summary(&self) -> &SessionSummary {
        &self.summary
    }

    /// Returns `true` when `summary_version` moved, so the index needs an update.
    pub fn changes_summary(&self, previous: Option<&SessionSummary>) -> bool {
        previous.is_none_or(|previous| previous.summary_version != self.summary.summary_version)
    }
}

/// What a successful commit assigned.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommitReceipt {
    /// The sequence of each event, in order.
    pub seqs: Vec<EventSeq>,
    /// The `queue_changes.change_seq` of each queue write, in order.
    pub change_seqs: Vec<u64>,
    /// The `summary_version` written.
    pub summary_version: u64,
}

/// A checked commit plus the aggregate as it will be once the commit succeeds.
#[derive(Clone, Debug)]
pub struct PlannedCommit {
    pub(crate) commit: SessionCommit,
    pub(crate) next: Session,
}

impl PlannedCommit {
    /// Returns the commit.
    pub const fn commit(&self) -> &SessionCommit {
        &self.commit
    }

    /// Returns the aggregate after the commit.
    pub const fn next(&self) -> &Session {
        &self.next
    }

    /// Splits it. Adopt the session only after the commit returned `Ok`.
    pub fn into_parts(self) -> (SessionCommit, Session) {
        (self.commit, self.next)
    }
}
