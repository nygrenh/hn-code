//! The actor-commit port: durable facts, ephemeral deltas, approvals, spools, reads.
use crate::prelude::*;

use std::fmt;

use agent::re_exports::{BoxFuture, CommandEnvironment, OutputSpool};
use session::{
    ContextView, Policy, ThinkingRead,
    re_exports::{ApprovalId, BlobRef, ItemId, SeenFilesUpdate, ToolCallId, TurnId},
};

pub use delta::{MAX_DELTA_BYTES, TurnDelta, TurnPhase};
pub use fact::{SummaryStart, TurnFact};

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
    /// Parent interruption.
    Interrupted,
}

impl fmt::Debug for ApprovalVerdict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Approved => "Approved",
            Self::Denied { .. } => "Denied",
            Self::TimedOut => "TimedOut",
            Self::CancelledByStop => "CancelledByStop",
            Self::Interrupted => "Interrupted",
        })
    }
}

/// What the commands of a new call run with.
#[derive(Clone, Debug)]
pub enum EnvironmentAnswer {
    /// Held by the call until its end.
    Ready(CommandEnvironment),
    /// The call must not be requested; the text tells the model why.
    Refused(String),
}

/// Why the engine gives up on a pending approval.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalCancel {
    /// Its script ended and the turn goes on; resolves `interrupted`.
    ParentAbort,
    /// A Stop or a spent budget ends the turn; resolves `cancelled_by_stop`.
    TurnHalt,
}

/// What a request is read from: one branch, down to its context root. Open and object-safe;
/// each method bounds its own reads.
pub trait ContextReads: Send + Sync {
    /// Reads the context root of the branch and everything after it, in one read
    /// transaction.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the read failed.
    fn read_context(&self, thinking: ThinkingRead) -> BoxFuture<'_, Result<ContextView, Error>>;

    /// Reads how the parent of `turn` ended, whatever a context read leaves out. `turn` is
    /// on the current branch, and the answer depends only on stored rows of its parent.
    ///
    /// `Ok(None)` means there is no parent or this port cannot tell; the engine then
    /// looks in the context view. The default returns that.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the read failed; the turn fails as for any port error.
    fn parent_end(&self, _turn: TurnId) -> BoxFuture<'_, Result<Option<crate::ParentEnd>, Error>> {
        Box::pin(async { Ok(None) })
    }

    /// Reads at most `max_bytes` from the start of `blob`, so the context can carry a
    /// long user message, a script or a round's replay state whole. `Ok(None)` means the
    /// blob is not readable through this port; then a message's preview or a comment for the
    /// script stands in, and replay state is left out. The default reads nothing.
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

/// What the engine needs from its session actor. Open and object-safe; the session
/// runtime implements it and tests fake it.
///
/// Per tool call the engine uses, in order: `commit(ToolCallRequested)`, for an
/// approval `commit(ApprovalRequested)` then [`Self::await_approval`],
/// [`Self::start_child`], [`Self::open_spool`], live output through
/// [`Self::delta`], and `commit(ToolCallCompleted)`. Children run concurrently; model parents run in order.
///
/// # Deadlines
///
/// Each method is bounded by the actor's `store_op_deadline`, except
/// [`Self::await_approval`], which waits as the session's policy says,
/// [`Self::wait_for_model`], which waits as long as the queue is, and the folder wait
/// behind [`TurnFact::ToolCallStarted`], bounded by `resource_wait_max`.
///
/// # Cancellation
///
/// The engine drains in-flight child work until the shared stop drain deadline.
/// Dropping an enqueued commit leaves its outcome with the actor. Turn completion
/// resolves open calls using authoritative durable state.
pub trait TurnPort: ContextReads {
    /// Opens invocation-scoped resources. Actor owns their lifetime.
    /// A failed or cancelled open leaves cleanup with the actor.
    /// # Errors
    /// [`ErrorKind::Port`] when staging cannot be opened.
    fn open_script(
        &self,
        parent: ToolCallId,
    ) -> BoxFuture<'_, Result<Box<dyn ScriptResources>, Error>>;

    /// Returns the slot this turn holds from its start, given back while the turn waits for
    /// an answer. Every call returns the same slot.
    fn turn_slot(&self) -> &dyn agent::Hold;

    /// Resolves an outstanding approval as `reason` says; an earlier answer stands.
    /// The actor owns the resolution once enqueued.
    /// # Errors
    /// [`ErrorKind::Port`] if the actor cannot resolve the approval.
    fn cancel_approval(
        &self,
        approval: ApprovalId,
        reason: ApprovalCancel,
    ) -> BoxFuture<'_, Result<(), Error>>;

    /// Reads the authoritative digest after all children close. Read-only.
    /// # Errors
    /// [`ErrorKind::Port`] if the actor cannot read it.
    fn child_digest(
        &self,
        parent: ToolCallId,
    ) -> BoxFuture<'_, Result<session::re_exports::ChildDigest, Error>>;

    /// Asks once per call that runs processes, before policy decides it. The answer is
    /// part of what policy and the user approve.
    ///
    /// Bounded by the port. Dropping the future changes nothing.
    fn command_environment(&self) -> BoxFuture<'_, EnvironmentAnswer>;

    /// Acquires the child folder ticket and commits Started, respecting cancellation.
    /// `environment` is checked after the last wait, so a call approved for one
    /// environment never starts in another.
    /// The actor retains an accepted ticket until terminal commit.
    /// # Errors
    /// [`ErrorKind::WorkspaceBusy`] or [`ErrorKind::ResourceBusy`] if the wait expired,
    /// [`ErrorKind::EnvironmentChanged`] if the project uses another environment now, or
    /// [`ErrorKind::Port`] on commit failure. Only a port error may leave Started behind.
    fn start_child(
        &self,
        fact: TurnFact,
        environment: Option<CommandEnvironment>,
        cancel: runtime_base::CancellationToken,
    ) -> BoxFuture<'_, Result<(), Error>>;

    /// Commits one fact and acks after the transaction; effects wait for this ack.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the commit failed. For `ToolCallStarted`,
    /// [`ErrorKind::WorkspaceBusy`] when the folder wait expired; nothing is committed then.
    fn commit(&self, fact: TurnFact) -> BoxFuture<'_, Result<(), Error>>;

    /// Offers an ephemeral update. Never blocks and cannot fail.
    fn delta(&self, delta: TurnDelta);

    /// Waits until the model server takes the request of `round`. The port holds the slot
    /// until that round's `RoundCompleted` or the end of the turn.
    ///
    /// The engine pauses the active budget; the wait has no deadline, and a Stop drops the
    /// future, which leaves the queue at once.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the server takes no more requests, as in a shutdown.
    fn wait_for_model(&self, round: u32) -> BoxFuture<'_, Result<(), Error>>;

    /// Waits until the model server of the turn's [`OtherWriter`](crate::OtherWriter) takes its
    /// requests. The port holds the slot until [`Self::leave_writer`] or the end of the turn, and
    /// the turn holds no other model slot meanwhile.
    ///
    /// As [`Self::wait_for_model`] otherwise.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the server takes no more requests, or the turn has no such writer.
    fn wait_for_writer(&self) -> BoxFuture<'_, Result<(), Error>>;

    /// Gives the slot of [`Self::wait_for_writer`] back.
    fn leave_writer(&self);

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

    /// Returns the session's current policy, read before each tool call is decided,
    /// so a rule remembered for one call applies to the next.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the read failed.
    fn read_policy(&self) -> BoxFuture<'_, Result<Policy, Error>>;

    /// Waits for the resolution of `approval`, whose `ApprovalRequested` was committed.
    ///
    /// The engine pauses the active budget and, once nothing of the turn works, gives back
    /// [`Self::turn_slot`] and the script's own slot. Only a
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
}

/// Scoped data, storage and output owned by a delegated invocation. Open and object-safe.
pub trait ScriptResources: agent::BranchReads + agent::ScriptStore + agent::ScriptOutput {
    /// Returns the script's files; `None` when scripts have no file access. Every call
    /// returns the same port.
    fn files(&self) -> Option<&dyn agent::ScriptFiles>;

    /// Returns what the branch has seen of the project's files, for the script's `write`
    /// and `edit` calls. Every call returns the same ledger.
    fn ledger(&self) -> Option<&dyn agent::ReadLedger>;

    /// Seals capture, stages what the script saw of the project's files and, for a
    /// successful parent, the manifest.
    /// The actor owns staged data through terminal acceptance, even if a waiter drops.
    /// # Errors
    /// [`ErrorKind::Port`] if sealing or staging failed.
    fn seal(&self, success: bool) -> BoxFuture<'_, Result<ScriptSeal, Error>>;
}

/// Sealed invocation evidence.
#[derive(Clone, Debug)]
pub struct ScriptSeal {
    pub capture: Option<session::re_exports::ToolCapture>,
    pub output: Option<agent::BlobRef>,
    pub manifest: Option<BlobRef>,
    /// What the script saw, whether it succeeded or not.
    pub seen_files: SeenFilesUpdate,
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn TurnPort>();
    assert_send_sync::<TurnFact>();
    assert_send_sync::<TurnDelta>();
};
