//! The actor-commit port: durable facts, ephemeral deltas, approvals, spools, reads.
use crate::prelude::*;

use std::fmt;

use agent::re_exports::{BoxFuture, OutputSpool};
use session::{
    BranchLimits, BranchView, Policy,
    re_exports::{ApprovalId, BlobRef, ItemId, ToolCallId},
};

pub use delta::{MAX_DELTA_BYTES, TurnDelta, TurnPhase};
pub use fact::TurnFact;

mod delta;
mod fact;

/// How an approval wait ended.
#[derive(Clone, Eq, PartialEq)]
pub enum ApprovalVerdict {
    /// The call may run.
    Approved,
    /// The call was denied; the model sees the reason.
    Denied {
        /// The responder's reason.
        reason: Option<String>,
    },
    /// The per-session timeout expired; treated as a denial.
    TimedOut,
    /// A Stop resolved the approval; the engine ends the turn as stopped.
    CancelledByStop,
}

impl fmt::Debug for ApprovalVerdict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Approved => "Approved",
            Self::Denied { .. } => "Denied",
            Self::TimedOut => "TimedOut",
            Self::CancelledByStop => "CancelledByStop",
        })
    }
}

/// What the engine needs from its session actor. Open and object-safe; the session
/// runtime implements it and tests fake it.
///
/// Per tool call the engine uses, in order: `commit(ToolCallRequested)`, for an
/// approval `commit(ApprovalRequested)` then [`Self::await_approval`],
/// `commit(ToolCallStarted)`, [`Self::open_spool`], live output through
/// [`Self::delta`], and `commit(ToolCallCompleted)`. Calls of one turn are sequential.
///
/// # Deadlines
///
/// Each method is bounded by the actor's `store_op_deadline`, except
/// [`Self::await_approval`], which waits as the session's policy says, and the
/// resource waits behind [`TurnFact::RoundStarted`] and [`TurnFact::ToolCallStarted`],
/// bounded by `resource_wait_max`.
///
/// # Cancellation
///
/// The engine may drop any returned future on Stop or an expired budget. A dropped
/// commit either committed or did not; the actor's turn completion closes what is
/// left open from its own state, guided by [`TurnReport::open_tool`](crate::TurnReport).
pub trait TurnPort: Send + Sync {
    /// Commits one fact and acks after the transaction; effects wait for this ack.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the commit failed. For `RoundStarted` and
    /// `ToolCallStarted`, [`ErrorKind::ResourceBusy`] or [`ErrorKind::WorkspaceBusy`]
    /// when a resource wait expired; nothing is committed then.
    fn commit(&self, fact: TurnFact) -> BoxFuture<'_, Result<(), Error>>;

    /// Offers an ephemeral update. Never blocks and cannot fail.
    fn delta(&self, delta: TurnDelta);

    /// The steer boundary: commits `SteerDelivered` for every pending steer item, in
    /// lane order, and returns them. Empty when none is pending.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the commit failed; nothing was delivered.
    fn deliver_steer(&self, before_round: u32) -> BoxFuture<'_, Result<Vec<ItemId>, Error>>;

    /// Returns pending steer items without delivering them. The turn is ending, so
    /// the actor's completion reverts them to normal turns.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the read failed.
    fn pending_steer(&self) -> BoxFuture<'_, Result<Vec<ItemId>, Error>>;

    /// Reads the active path with the current turn so far, in one read transaction.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the read failed.
    fn read_branch(&self, limits: BranchLimits) -> BoxFuture<'_, Result<BranchView, Error>>;

    /// Returns the session's current policy, read before each tool call is decided,
    /// so a rule remembered for one call applies to the next.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the read failed.
    fn read_policy(&self) -> BoxFuture<'_, Result<Policy, Error>>;

    /// Waits for the resolution of `approval`, whose `ApprovalRequested` was committed.
    ///
    /// No resources are held and the engine pauses the active budget. Only a
    /// `RespondApproval`, the session's approval timeout or a Stop ends the wait.
    ///
    /// # Cancellation
    ///
    /// The engine drops the future when its token fires; the actor's Stop transaction
    /// has then resolved the approval `cancelled_by_stop`. Dropping it changes nothing.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the actor cannot answer.
    fn await_approval(&self, approval: ApprovalId)
    -> BoxFuture<'_, Result<ApprovalVerdict, Error>>;

    /// Opens the full-output spool of `tool_call`, after its `ToolCallStarted` acked.
    ///
    /// The engine drops the spool after the call's `ToolCallCompleted` was acked, or
    /// when the turn ends without it; the actor discards the spool file once the
    /// completion commits and attaches it to an interrupted call on recovery.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the spool cannot be created; the tool does not run.
    fn open_spool(
        &self,
        tool_call: ToolCallId,
    ) -> BoxFuture<'_, Result<Box<dyn OutputSpool>, Error>>;

    /// Reads at most `max_bytes` from the start of `blob`, so the context can carry a
    /// long user message or a round's replay state whole. `Ok(None)` means the blob is
    /// not readable through this port; a message's preview then stands in and replay
    /// state is left out. The default reads nothing.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the read failed; the turn fails as for any port error.
    fn read_blob(
        &self,
        _blob: BlobRef,
        _max_bytes: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        Box::pin(async { Ok(None) })
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn TurnPort>();
    assert_send_sync::<TurnFact>();
    assert_send_sync::<TurnDelta>();
};
