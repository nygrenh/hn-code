//! Durable facts of a running turn, in the order the engine commits them.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, num::NonZeroU16, time::Duration};

use agent::{
    ReplayState, ServedModel, ServedProvider, StructuredDiff, ToolArgs, ToolName, ToolOutcome,
};
use session::{
    ModelChoice, PlanDraft, ToolDecision,
    re_exports::{
        ApprovalId, ApprovalScope, AttemptId, BlobRef, BlockId, BlockKind, BoundedVec, ChildDigest,
        EffectSet, Effects, EnvironmentIdentity, FailureClass, FinishReason, ModelCallStatus,
        RoundAdmission, SeenFilesUpdate, SummaryChoiceId, SummaryId, ToolCallId, ToolCapture,
        ToolDeadline, ToolOrigin, ToolStatus, ToolSubject, Usage,
    },
};

use crate::{SummaryError, SummaryText};

/// One durable fact of the running turn. The engine mints the ids.
///
/// The actor adds the turn id, places long text in blobs, and commits one transaction.
#[derive(Clone)]
#[expect(
    clippy::large_enum_variant,
    reason = "bounded child digest in the actor fact channel"
)]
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
    /// `ToolCallRequested`, committed serially at each parent or child admission.
    ToolCallRequested {
        /// The call.
        tool_call: ToolCallId,
        /// The round.
        round: u32,
        /// Model or script origin.
        origin: ToolOrigin,
        /// The immutable policy subject.
        subject: ToolSubject,
        /// The tool.
        tool_name: ToolName,
        /// The declared effects; `External` for a tool not in the registry.
        effects: EffectSet,
        /// The provider's exact argument text.
        args: ToolArgs,
        /// The policy decision with its matched rule; `NotPermitted` for a tool that
        /// is not in the registry or was not offered this round.
        decision: ToolDecision,
        /// The captured environment it was decided with; the actor repeats it in the
        /// approval, the start and the completion.
        environment: Option<EnvironmentIdentity>,
    },
    /// `ApprovalRequested` for a `NeedsApproval` call. The actor adds the args
    /// preview and the policy's `timeout_at`, and starts the session timeout.
    ApprovalRequested {
        /// The approval.
        approval: ApprovalId,
        /// The call.
        tool_call: ToolCallId,
        /// The tool.
        tool_name: ToolName,
        /// The declared effects.
        effects: EffectSet,
        /// The provider's exact argument text.
        args: ToolArgs,
        /// What the call would change, when its tool can tell. The actor stores a large
        /// one as absent.
        diff: Option<StructuredDiff>,
        /// Explicit allowed remember scopes.
        remember_scopes: BoundedVec<ApprovalScope, 3>,
    },
    /// `ToolCallStarted`; the pre-effect record of a tool execution.
    ToolCallStarted {
        /// The call.
        tool_call: ToolCallId,
        /// Its attempt row.
        attempt: AttemptId,
        /// The tool's deadline.
        deadline: Duration,
        /// Which clock bounds the invocation.
        deadline_class: ToolDeadline,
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
        /// `Possible` when an effectful tool ended early (timed out, cancelled or
        /// failed), so some of its effects may have landed.
        partial_effects: Effects,
        /// Domain-derived child summary.
        child_digest: Option<ChildDigest>,
        /// Capture evidence.
        capture: Option<ToolCapture>,
        /// Published branch store manifest.
        store_manifest: Option<BlobRef>,
        /// What a script did to the files its branch has seen.
        seen_files: SeenFilesUpdate,
        /// The plan a successful script proposed; stored with this fact or not at all.
        plan: Option<PlanDraft>,
    },
    /// Closes the admitted prefix of a provider round.
    RoundAdmissionClosed {
        round: u32,
        admission: RoundAdmission,
    },
    /// `ContextSummaryStarted`; the pre-effect record of the writer's requests.
    SummaryStarted(SummaryStart),
    /// `ContextRootCreated` or `ContextSummaryFailed`; ends the started summary, not the turn.
    SummaryEnded {
        /// What the writer returned.
        result: Box<Result<SummaryText, SummaryError>>,
        /// From the start of the run to its end, without the wait for a model server.
        latency: Duration,
    },
    /// `ModelCallCompleted`. Not sent after a Stop or a spent budget: completion closes it.
    RoundCompleted {
        /// The round.
        round: u32,
        /// How the call ended.
        status: ModelCallStatus,
        /// Representable model call intents.
        intent_count: u32,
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
        /// The model that served the call, when the provider reported it.
        served_model: Option<ServedModel>,
        /// The upstream provider that served the call, when a router reported it.
        served_provider: Option<ServedProvider>,
        /// The round's opaque provider state; only on an `Ok` call. The actor
        /// makes a blob when it does not fit inline.
        replay: Option<ReplayState>,
    },
}

/// A summary the turn starts before its next round.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryStart {
    /// The run.
    pub summary: SummaryId,
    /// Whether the provider refused the last request for its size.
    pub refused: bool,
    /// Another model that writes it; `None` is the turn's own.
    pub writer: Option<ModelChoice>,
    /// The answer that chose the writer.
    pub choice: Option<SummaryChoiceId>,
    /// The version of the request for a summary.
    pub prompt_version: NonZeroU16,
    /// Estimated tokens of the next request without the summary.
    pub tokens_before: u64,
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
            Self::ApprovalRequested {
                approval,
                tool_call,
                ..
            } => formatter
                .debug_struct("ApprovalRequested")
                .field("approval", approval)
                .field("tool_call", tool_call)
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
                tool_call,
                status,
                partial_effects,
                plan,
                ..
            } => formatter
                .debug_struct("ToolCallCompleted")
                .field("tool_call", tool_call)
                .field("status", status)
                .field("partial_effects", partial_effects)
                .field("plan", &plan.is_some())
                .finish_non_exhaustive(),
            Self::SummaryStarted(start) => start.fmt(formatter),
            Self::SummaryEnded { result, .. } => formatter
                .debug_struct("SummaryEnded")
                .field("result", result)
                .finish_non_exhaustive(),
            Self::RoundAdmissionClosed { round, admission } => formatter
                .debug_struct("RoundAdmissionClosed")
                .field("round", round)
                .field("admission", admission)
                .finish(),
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
