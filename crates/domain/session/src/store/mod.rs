//! The `SessionStore` port (S3-3 §10).
use crate::prelude::*;

use std::path::Path;

use base::BoxFuture;
use event_log::ChainHead;
use event_records::{BlobRef, EventSeq, StopTarget};
use id_base::{ApprovalId, ItemId, ToolCallId, TurnId};
use integrity_base::BlobDigest;
use time_base::Timestamp;
use work_queue::{ItemHistory, WorkItem};

use crate::{
    ApprovalRecord, BranchTurn, CommitReceipt, ContextView, IdempotencyRecord, IdempotencyRef,
    MessageRecord, ReadFrom, SeenFilesRecord, SessionCommit, ThinkingRead,
};

pub use values::{
    ActiveParentProgress, ActorInstance, EventPage, Fence, Lease, OpenMode, QueueChange,
    QueueDelta, QueueMeta, QueueRead, QueueSnapshot, RunningRows, RunningToolProgress, SessionMeta,
    SessionSnapshot, SessionSummary, TitleOrigin,
};

mod calls;
mod script;
mod values;
pub use calls::{CallFilter, CallHead, subject_text};
pub use script::{ChildCursor, ChildPage, OpenChildren, ParentTurn, ScriptCursor, ScriptPage};

/// Which durable approval rows are selected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalListFilter {
    /// Unresolved approvals only.
    Pending,
    /// All approval states.
    Recent,
}

/// Opens session databases. An open, object-safe port.
///
/// Deadlines, cancellation and errors follow [`SessionDb`]. A cancelled `create` leaves
/// at most a directory that the caller's reconcile removes, never a half-written database
/// under its final name, because the caller creates it in a temporary directory (§8.1).
pub trait SessionStore: Send + Sync {
    /// Creates the database with `session_meta`, a fence-0 clean `actor_lease`,
    /// `queue_meta`, then writes `genesis`.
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

    /// Reads what a request on the branch of `leaf` starts from: the root `from` names and all
    /// turns since its anchor. One read transaction, turns newest first through
    /// [`ContextReader`](crate::ContextReader). Nothing older than the anchor is read.
    ///
    /// # Errors
    ///
    /// `NotFound` when `leaf` or `from` names nothing stored, and `Corrupt` when the branch ends without
    /// meeting the anchor.
    fn read_context(
        &self,
        leaf: TurnId,
        from: ReadFrom,
        thinking: ThinkingRead,
    ) -> BoxFuture<'_, Result<ContextView, Error>>;

    /// Reads one whole turn without thinking blocks or script children.
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown turn.
    fn read_turn(&self, turn: TurnId) -> BoxFuture<'_, Result<BranchTurn, Error>>;

    /// Reads whole child rows ordered by parent-relative ordinal.
    ///
    /// The initial page fixes the high-water mark. Later pages exclude newer admissions;
    /// open rows may change between snapshots. Completed parents are immutable.
    ///
    /// # Errors
    /// Invalid cursor ownership or a page smaller than the next whole row, unknown parent,
    /// non-delegated origin, and the common errors.
    fn read_children(
        &self,
        parent: ToolCallId,
        cursor: Option<ChildCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<ChildPage, Error>>;

    /// Reads the children of `parent` that have not completed, lowest ordinals first,
    /// with their exact count. Empty for a completed parent. There is no cursor: rows
    /// left out are counted in the total and are in [`Self::read_children`]'s pages.
    ///
    /// # Errors
    /// A limit smaller than the first whole row, unknown parent, non-delegated origin,
    /// and the common errors.
    fn read_open_children(
        &self,
        parent: ToolCallId,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<OpenChildren, Error>>;

    /// Reads how the parent of `turn` ended, whatever a branch read would leave out.
    ///
    /// # Errors
    /// `NotFound` for an unknown turn, and the common errors; a root turn is `None`.
    fn parent_turn(&self, turn: TurnId) -> BoxFuture<'_, Result<Option<ParentTurn>, Error>>;

    /// Reads whole model-origin delegated rows in requested sequence order.
    ///
    /// The initial page fixes the high-water mark. Later pages exclude newer admissions.
    /// # Errors
    /// Invalid cursor ownership, insufficient byte limit, unknown turn and common errors.
    fn read_scripts(
        &self,
        turn: TurnId,
        cursor: Option<ScriptCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<ScriptPage, Error>>;

    /// Reads up to `limit` calls that `filter` selects on the branch ending in `leaf`,
    /// newest request first.
    ///
    /// Reads only the subjects of the calls it passes over; the caller's deadline bounds that.
    /// # Errors
    /// Only the common errors; an unknown leaf has no calls.
    fn branch_calls(
        &self,
        leaf: TurnId,
        filter: CallFilter,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<CallHead>, Error>>;

    /// Reads one authoritative tool row by call identity.
    ///
    /// # Errors
    /// Only the common errors; missing calls return `None`.
    fn tool_call(
        &self,
        call: ToolCallId,
    ) -> BoxFuture<'_, Result<Option<crate::ToolCallRecord>, Error>>;

    /// Reads the current immutable store manifest pointer for a turn.
    ///
    /// # Errors
    /// Unknown turn and common errors.
    fn store_manifest(&self, turn: TurnId) -> BoxFuture<'_, Result<Option<BlobRef>, Error>>;

    /// Reads which list of seen files a turn has now.
    ///
    /// # Errors
    /// Unknown turn and common errors.
    fn seen_files(&self, turn: TurnId) -> BoxFuture<'_, Result<SeenFilesRecord, Error>>;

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

    /// Reads approvals newest-request-first, optionally before an exclusive request sequence.
    ///
    /// The caller sets its deadline. Limits are 1..=256; cancellation leaves no changes.
    /// # Errors
    /// Invalid limit/cursor and the common errors.
    fn list_approvals(
        &self,
        filter: ApprovalListFilter,
        before: Option<EventSeq>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<ApprovalRecord>, Error>>;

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
