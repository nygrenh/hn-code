//! The `SessionStore` port (S3-3 §10).
use crate::prelude::*;

use std::path::Path;

use base::BoxFuture;
use event_log::ChainHead;
use event_records::{BlobRef, EventSeq, StopTarget};
use id_base::{ApprovalId, ItemId, TurnId};
use integrity_base::BlobDigest;
use time_base::Timestamp;
use work_queue::{ItemHistory, WorkItem};

use crate::{
    ApprovalRecord, BranchLimits, BranchView, CommitReceipt, IdempotencyRecord, IdempotencyRef,
    MessageRecord, SessionCommit,
};

pub use values::{
    ActorInstance, EventPage, Fence, Lease, OpenMode, QueueChange, QueueDelta, QueueMeta,
    QueueRead, QueueSnapshot, RunningRows, SessionMeta, SessionSnapshot, SessionSummary,
    TitleOrigin,
};

mod values;

/// Opens session databases. An open, object-safe port.
///
/// Deadlines, cancellation and errors follow [`SessionDb`]. A cancelled `create` leaves
/// at most a directory that the caller's reconcile removes, never a half-written database
/// under its final name, because the caller creates it in a temporary directory (§8.1).
pub trait SessionStore: Send + Sync {
    /// Creates the database with `session_meta`, a fence-0 clean `actor_lease`,
    /// `queue_meta`, an absent `workspace`, then writes `genesis`.
    ///
    /// # Errors
    ///
    /// `Conflict` when the path holds a database, `SchemaMismatch`, `Misconfigured`, `Io`,
    /// and the common [`SessionDb`] errors. Nothing is left behind by an `Err` after open.
    fn create<'a>(
        &'a self,
        path: &'a Path,
        meta: SessionMeta,
        genesis: SessionCommit,
    ) -> BoxFuture<'a, Result<Box<dyn SessionDb>, Error>>;

    /// Opens through `open_sqlite`, checks `application_id` and runs migrations.
    ///
    /// # Errors
    ///
    /// `NotFound`, `SchemaMismatch` for an unknown migration or wrong application id,
    /// `Misconfigured` for a pragma that did not take effect, `Io`, and the common errors.
    fn open<'a>(
        &'a self,
        path: &'a Path,
        mode: OpenMode,
    ) -> BoxFuture<'a, Result<Box<dyn SessionDb>, Error>>;
}

/// One session database. An open, object-safe port; `hn-code-session-sqlite` implements it.
///
/// # Contract of every method
///
/// - **Deadlines:** the store sets none beyond the SQLite busy timeout. The caller owns
///   `store_op_deadline` and wraps the future; expiry is an actor failure.
/// - **Cancellation:** dropping a write's future before `COMMIT` rolls it back. Once commit
///   has begun it may have applied, so the actor treats a drop as fatal and reopens.
/// - **Atomicity:** each method is one `BEGIN IMMEDIATE` transaction or one read snapshot.
///   Every write first runs the fence update and fails `FenceLost` without a change.
/// - **Ordering:** one writer connection, so writes apply as issued. Reads see committed
///   state only.
/// - **Blocking:** implementations isolate SQLite work from executor workers.
/// - **Clock:** the store reads no clock; times come from the commit.
/// - **Post-error state:** `Err` means nothing was written.
///
/// # Errors common to every method
///
/// `Busy` when a lock wait exceeded the busy timeout, `Database` on an operational SQLite
/// failure with its source kept, and `Corrupt` when a stored row fails validation, naming
/// the entity. Per-method sections omit them.
///
/// # Panics
///
/// Implementations do not panic on stored data or operational failures.
pub trait SessionDb: Send + Sync {
    /// Reads `session_meta`, for the identity check and startup adoption.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn meta(&self) -> BoxFuture<'_, Result<SessionMeta, Error>>;

    /// Takes the lease: `fence + 1`, this `holder`, `clean_close := 0` (§8.5 step 3).
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn acquire(
        &self,
        instance: ActorInstance,
        now: Timestamp,
    ) -> BoxFuture<'_, Result<Lease, Error>>;

    /// Stream-verifies the whole chain and every column against its record (§8.5 step 4).
    ///
    /// Writes nothing. An unknown kind is `Corrupt` on the master (§4.5).
    ///
    /// # Errors
    ///
    /// `Corrupt` on the first bad record, and `NotFound` for an empty log.
    fn verify_chain(&self) -> BoxFuture<'_, Result<ChainHead, Error>>;

    /// Loads the snapshot in one read transaction.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn load(&self) -> BoxFuture<'_, Result<SessionSnapshot, Error>>;

    /// Commits one [`SessionCommit`] atomically.
    ///
    /// Run with deferred foreign keys: some rows of one commit reference each other, for
    /// example `approvals.remember_rule_id` and the rule added by the next event. Write events
    /// before the rows anchored to them, and check the fence and `expected_head` first. The
    /// item's terminal state and its end event are therefore both present or both absent.
    ///
    /// # Errors
    ///
    /// `FenceLost` for a stale lease, `Conflict` when the head moved or on a stale item
    /// revision, `IdempotencyConflict` when the key already holds another digest, and
    /// `LimitExceeded` for a storage bound.
    fn commit<'a>(
        &'a self,
        lease: &'a Lease,
        commit: SessionCommit,
    ) -> BoxFuture<'a, Result<CommitReceipt, Error>>;

    /// Rewrites all projection tables from `events` and `work_items` in one transaction.
    ///
    /// For a head mismatch on open (§8.5 step 5). Drives `project` and writes each delta,
    /// taking the status from `derive_status` and `error_mark_from_rows`.
    ///
    /// # Errors
    ///
    /// `FenceLost`, and `Corrupt` when an event fails projection.
    fn rebuild_projections<'a>(
        &'a self,
        lease: &'a Lease,
    ) -> BoxFuture<'a, Result<SessionSummary, Error>>;

    /// Reads whole records from `from_seq`, up to about `max_bytes`, at least one.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn read_events(
        &self,
        from_seq: EventSeq,
        max_bytes: u32,
    ) -> BoxFuture<'_, Result<EventPage, Error>>;

    /// Reads current rows of items changed after `change_seq`.
    ///
    /// # Errors
    ///
    /// Only the common errors; a cursor below the floor is a value, not an error.
    fn read_queue_since(&self, change_seq: u64) -> BoxFuture<'_, Result<QueueRead, Error>>;

    /// Reads all non-terminal items plus the `recent_terminal` newest terminal ones.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn queue_snapshot(&self, recent_terminal: u32) -> BoxFuture<'_, Result<QueueSnapshot, Error>>;

    /// Reads one item in any state, for a retry or a Stop of a terminal target.
    ///
    /// # Errors
    ///
    /// Only the common errors; an absent item is `None`.
    fn work_item(&self, item: ItemId) -> BoxFuture<'_, Result<Option<WorkItem>, Error>>;

    /// Reads up to `limit` newest attempts of `item` and up to `limit` newest items
    /// retrying it; an unknown item has an empty history.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn item_history(&self, item: ItemId, limit: u16) -> BoxFuture<'_, Result<ItemHistory, Error>>;

    /// Reads a branch in one read transaction, turns newest first through
    /// [`BranchViewBuilder`](crate::BranchViewBuilder).
    ///
    /// # Errors
    ///
    /// `NotFound` when `leaf` names no turn.
    fn branch_view(
        &self,
        leaf: TurnId,
        limits: BranchLimits,
    ) -> BoxFuture<'_, Result<BranchView, Error>>;

    /// Reads a turn's user message, for regenerate.
    ///
    /// # Errors
    ///
    /// Only the common errors; an absent turn is `None`.
    fn user_message(&self, turn: TurnId) -> BoxFuture<'_, Result<Option<MessageRecord>, Error>>;

    /// Reads one approval, for `ListApprovals`.
    ///
    /// # Errors
    ///
    /// Only the common errors; an absent approval is `None`.
    fn approval(
        &self,
        approval: ApprovalId,
    ) -> BoxFuture<'_, Result<Option<ApprovalRecord>, Error>>;

    /// Reads the `stop_targets` of one Stop.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn stop_targets(&self, stop_item: ItemId) -> BoxFuture<'_, Result<Vec<StopTarget>, Error>>;

    /// Reads an idempotency record.
    ///
    /// # Errors
    ///
    /// Only the common errors; a missing or pruned key is `None`.
    fn idempotency(
        &self,
        reference: IdempotencyRef,
    ) -> BoxFuture<'_, Result<Option<IdempotencyRecord>, Error>>;

    /// Returns whether a `blob_refs` row names `digest`, the `ReadBlob` check.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn blob_authorised(&self, digest: BlobDigest) -> BoxFuture<'_, Result<bool, Error>>;

    /// Reads a `blobs` row, to resolve a queue payload's digest at claim.
    ///
    /// # Errors
    ///
    /// Only the common errors; an unregistered digest is `None`.
    fn blob(&self, digest: BlobDigest) -> BoxFuture<'_, Result<Option<BlobRef>, Error>>;

    /// Sets `clean_close := 1` under the fence and checkpoints the WAL.
    ///
    /// # Errors
    ///
    /// `FenceLost` for a stale lease.
    fn close_clean<'a>(&'a self, lease: &'a Lease) -> BoxFuture<'a, Result<(), Error>>;
}
