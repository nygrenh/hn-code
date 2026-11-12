//! The actor-commit port: durable facts, ephemeral deltas, and the actor's reads.
use crate::prelude::*;

use std::{fmt, time::Duration};

use agent::{ProviderCallId, ToolArgs, ToolName, ToolOutcome, re_exports::BoxFuture};
use session::{
    BranchLimits, BranchView, Policy, ToolDecision,
    re_exports::{
        AttemptId, BlockId, BlockKind, EffectSet, FailureClass, FinishReason, ItemId,
        ModelCallStatus, ToolCallId, ToolStatus, Usage,
    },
};

/// One durable fact of the running turn. The engine mints the ids.
///
/// The actor adds the turn id, places long text in blobs, and commits one transaction.
#[derive(Clone)]
pub enum TurnFact {
    /// `ModelCallStarted`; the pre-effect record of a provider call.
    RoundStarted {
        /// The round, from 1.
        round: u32,
        /// The assembled context size.
        context_bytes: u64,
        /// The turns in the context.
        context_turns: u32,
    },
    /// `BlockStarted`.
    BlockStarted {
        /// The block.
        block: BlockId,
        /// The round.
        round: u32,
        /// The ordinal within the turn.
        ordinal: u32,
        /// The kind.
        kind: BlockKind,
    },
    /// `BlockCompleted{partial: false}`.
    BlockCompleted {
        /// The block.
        block: BlockId,
        /// The full text; the actor makes a blob when it does not fit inline.
        text: String,
    },
    /// `ToolCallRequested`.
    ToolCallRequested {
        /// The call.
        tool_call: ToolCallId,
        /// The round.
        round: u32,
        /// The ordinal within the round.
        ordinal: u32,
        /// The provider's id.
        provider_call_id: ProviderCallId,
        /// The tool.
        tool_name: ToolName,
        /// The declared effects; `External` for a tool not in the registry.
        effects: EffectSet,
        /// The provider's exact argument text.
        args: ToolArgs,
        /// The policy decision.
        decision: ToolDecision,
    },
    /// `ToolCallStarted`; the pre-effect record of a tool execution.
    ToolCallStarted {
        /// The call.
        tool_call: ToolCallId,
        /// Its attempt row.
        attempt: AttemptId,
        /// The tool's deadline.
        deadline: Duration,
    },
    /// `ToolCallCompleted`.
    ToolCallCompleted {
        /// The call.
        tool_call: ToolCallId,
        /// The status to store, which may be engine-originated.
        status: ToolStatus,
        /// Text, output and diff; the actor writes the diff blob.
        outcome: ToolOutcome,
        /// The execution time; `None` when the tool never ran.
        duration: Option<Duration>,
    },
    /// `ModelCallCompleted`. Not sent after a Stop or a spent budget: completion closes it.
    RoundCompleted {
        /// The round.
        round: u32,
        /// How the call ended.
        status: ModelCallStatus,
        /// The provider's finish reason.
        finish_reason: Option<FinishReason>,
        /// The failure class of a failed call.
        error_class: Option<FailureClass>,
        /// The usage.
        usage: Usage,
        /// The call's duration.
        latency: Duration,
        /// The time to the first stream event.
        first_event: Option<Duration>,
    },
}

impl fmt::Debug for TurnFact {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RoundStarted { round, .. } => formatter
                .debug_struct("RoundStarted")
                .field("round", round)
                .finish_non_exhaustive(),
            Self::BlockStarted { block, kind, .. } => formatter
                .debug_struct("BlockStarted")
                .field("block", block)
                .field("kind", kind)
                .finish_non_exhaustive(),
            Self::BlockCompleted { block, text } => formatter
                .debug_struct("BlockCompleted")
                .field("block", block)
                .field("text_bytes", &text.len())
                .finish(),
            Self::ToolCallRequested {
                tool_call,
                tool_name,
                decision,
                ..
            } => formatter
                .debug_struct("ToolCallRequested")
                .field("tool_call", tool_call)
                .field("tool_name", tool_name)
                .field("decision", decision)
                .finish_non_exhaustive(),
            Self::ToolCallStarted {
                tool_call,
                deadline,
                ..
            } => formatter
                .debug_struct("ToolCallStarted")
                .field("tool_call", tool_call)
                .field("deadline", deadline)
                .finish_non_exhaustive(),
            Self::ToolCallCompleted {
                tool_call, status, ..
            } => formatter
                .debug_struct("ToolCallCompleted")
                .field("tool_call", tool_call)
                .field("status", status)
                .finish_non_exhaustive(),
            Self::RoundCompleted {
                round,
                status,
                error_class,
                ..
            } => formatter
                .debug_struct("RoundCompleted")
                .field("round", round)
                .field("status", status)
                .field("error_class", error_class)
                .finish_non_exhaustive(),
        }
    }
}

/// What the turn is doing, for `TurnProgress`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnPhase {
    /// A provider call was sent.
    WaitingForModel,
    /// The stream delivered its first event.
    Streaming,
    /// A tool is executing.
    RunningTool,
    /// A tool call waits for its approval.
    AwaitingApproval,
}

/// One ephemeral update; it bypasses the store and may be dropped.
///
/// Text is one provider fragment. The actor buffers open blocks and chunks for the wire.
#[derive(Clone)]
pub enum TurnDelta {
    /// Text of an open block, in order.
    Block {
        /// The block.
        block: BlockId,
        /// The fragment.
        text: String,
    },
    /// Argument text of a call not yet requested durably.
    ToolArgs {
        /// The id its `ToolCallRequested` will carry.
        tool_call: ToolCallId,
        /// The fragment.
        json: String,
    },
    /// Live output of a running tool.
    ToolOutput {
        /// The call.
        tool_call: ToolCallId,
        /// The chunk.
        chunk: String,
    },
    /// The turn's phase changed.
    Phase {
        /// The round.
        round: u32,
        /// The phase.
        phase: TurnPhase,
    },
}

impl fmt::Debug for TurnDelta {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Block { block, text } => formatter
                .debug_struct("Block")
                .field("block", block)
                .field("text_bytes", &text.len())
                .finish(),
            Self::ToolArgs { tool_call, json } => formatter
                .debug_struct("ToolArgs")
                .field("tool_call", tool_call)
                .field("json_bytes", &json.len())
                .finish(),
            Self::ToolOutput { tool_call, chunk } => formatter
                .debug_struct("ToolOutput")
                .field("tool_call", tool_call)
                .field("chunk_bytes", &chunk.len())
                .finish(),
            Self::Phase { round, phase } => formatter
                .debug_struct("Phase")
                .field("round", round)
                .field("phase", phase)
                .finish(),
        }
    }
}

/// A tool call that needs a durable approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalWait {
    /// The call.
    pub tool_call: ToolCallId,
    /// The tool.
    pub tool_name: ToolName,
    /// The effects.
    pub effects: EffectSet,
    /// The arguments.
    pub args: ToolArgs,
}

/// How an approval wait ended without a Stop.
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
}

impl fmt::Debug for ApprovalVerdict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Approved => "Approved",
            Self::Denied { .. } => "Denied",
            Self::TimedOut => "TimedOut",
        })
    }
}

/// What the engine needs from its session actor. Open and object-safe; the session
/// runtime implements it and tests fake it.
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
/// left open from its own state.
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

    /// Returns the session's current policy, read before each tool call is decided.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the read failed.
    fn read_policy(&self) -> BoxFuture<'_, Result<Policy, Error>>;

    /// Requests an approval and waits for its verdict. No resources are held and the
    /// active budget is paused. Until P4 a stub may answer `Denied` at once.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the request failed.
    fn await_approval(&self, wait: ApprovalWait) -> BoxFuture<'_, Result<ApprovalVerdict, Error>>;
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn TurnPort>();
    assert_send_sync::<TurnFact>();
    assert_send_sync::<TurnDelta>();
};
