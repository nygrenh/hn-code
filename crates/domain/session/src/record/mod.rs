//! Row images of the projection tables (S3-3 §3.2).
//!
//! Passive records: the store writes them from a [`ProjectionDelta`](crate::ProjectionDelta)
//! and reads them back into a snapshot, validating through its private row types.
use crate::prelude::*;

use event_records::{
    ArgsContent, AttachmentRef, BlobRef, BlockKind, BoundedText, Content, DiffSummary, EffectSet,
    EventSeq, FinishReason, GitRev, ModelCallStatus, ReplayContent, ToolStatus, Usage,
    WorkspaceAction,
};
use id_base::{ApprovalId, AttemptId, BlockId, ItemId, MessageId, ProfileId, ToolCallId, TurnId};
use time_base::Timestamp;
use work_queue::{Actor, Effects, FailureClass, Mode};

use crate::{AllowRule, ApprovalResolution, ToolDecision, TurnOrigin, WorkspaceActionEnd};

text_enum!(
    /// `turns.state`.
    TurnState, "turn_state" {
        /// Running.
        Running = "running",
        /// Finished normally.
        Completed = "completed",
        /// Ended by a Stop.
        Stopped = "stopped",
        /// Failed.
        Failed = "failed",
        /// Ended by a crash or shutdown.
        Interrupted = "interrupted",
    }
);

text_enum!(
    /// `messages.origin`.
    MessageOrigin, "message_origin" {
        /// The message that opened the turn.
        User = "user",
        /// A delivered steer.
        Steer = "steer",
    }
);

text_enum!(
    /// `blocks.state`.
    BlockState, "block_state" {
        /// Streaming.
        Open = "open",
        /// Completed.
        Completed = "completed",
        /// Aborted.
        Aborted = "aborted",
    }
);

text_enum!(
    /// `tool_calls.state`.
    ToolCallState, "tool_call_state" {
        /// Proposed; may have an answered approval.
        Requested = "requested",
        /// Waits for an approval.
        AwaitingApproval = "awaiting_approval",
        /// Executing.
        Running = "running",
        /// Ended.
        Completed = "completed",
    }
);

/// One `allow_rules` row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowRuleRecord {
    /// The rule.
    pub rule: AllowRule,
    /// The event that added it.
    pub added_seq: EventSeq,
    /// The event that removed it.
    pub removed_seq: Option<EventSeq>,
    /// Who added it.
    pub added_by: Actor,
}

/// One `turns` row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnRecord {
    /// The turn.
    pub turn_id: TurnId,
    /// Its item.
    pub item_id: ItemId,
    /// The parent.
    pub parent_turn_id: Option<TurnId>,
    /// The superseded turn.
    pub supersedes_turn_id: Option<TurnId>,
    /// The origin.
    pub origin: TurnOrigin,
    /// Parent depth + 1; a root has 0.
    pub depth: u32,
    /// The state.
    pub state: TurnState,
    /// The resolved profile.
    pub profile_id: Option<ProfileId>,
    /// The resolved provider kind.
    pub provider_kind: BoundedText<32>,
    /// The resolved model.
    pub model: BoundedText<128>,
    /// The resolved mode.
    pub mode: Mode,
    /// The failure class when failed.
    pub failure_class: Option<FailureClass>,
    /// The effects when interrupted.
    pub interrupted_effects: Option<Effects>,
    /// Completed rounds.
    pub rounds: u32,
    /// Accumulated usage.
    pub usage: Usage,
    /// Active time when finished.
    pub active_ms: Option<u64>,
    /// The `TurnStarted` event.
    pub started_seq: EventSeq,
    /// The `TurnFinished` event.
    pub finished_seq: Option<EventSeq>,
    /// When it started.
    pub started_at: Timestamp,
    /// When it finished.
    pub finished_at: Option<Timestamp>,
}

/// One `messages` row with its `message_attachments`.
#[derive(Clone, Eq, PartialEq)]
pub struct MessageRecord {
    /// The message.
    pub message_id: MessageId,
    /// The turn.
    pub turn_id: TurnId,
    /// The turn's or steer's item.
    pub item_id: ItemId,
    /// The origin.
    pub origin: MessageOrigin,
    /// The round it precedes; 0 for the turn's user message.
    pub before_round: u32,
    /// The content.
    pub content: Content,
    /// The attachments in ordinal order.
    pub attachments: Vec<AttachmentRef>,
    /// The event.
    pub seq: EventSeq,
}
debug_fields!(MessageRecord: message_id, turn_id, item_id, origin, before_round, seq);

/// One `blocks` row.
#[derive(Clone, Eq, PartialEq)]
pub struct BlockRecord {
    /// The block.
    pub block_id: BlockId,
    /// The turn.
    pub turn_id: TurnId,
    /// The round.
    pub round: u32,
    /// The ordinal within the turn.
    pub ordinal: u32,
    /// The kind.
    pub kind: BlockKind,
    /// The state.
    pub state: BlockState,
    /// Whether a Stop cut it short.
    pub partial: bool,
    /// The content once completed.
    pub content: Option<Content>,
    /// The `BlockStarted` event.
    pub started_seq: EventSeq,
    /// The ending event.
    pub ended_seq: Option<EventSeq>,
}
debug_fields!(BlockRecord: block_id, turn_id, round, ordinal, kind, state, partial);

/// One `model_calls` row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelCallRecord {
    /// The turn.
    pub turn_id: TurnId,
    /// The round.
    pub round: u32,
    /// The profile.
    pub profile_id: ProfileId,
    /// The model.
    pub model: BoundedText<128>,
    /// The status once completed.
    pub status: Option<ModelCallStatus>,
    /// The finish reason.
    pub finish_reason: Option<FinishReason>,
    /// The failure class.
    pub error_class: Option<FailureClass>,
    /// The usage once completed.
    pub usage: Option<Usage>,
    /// The latency.
    pub latency_ms: Option<u64>,
    /// The time to the first stream event.
    pub first_event_ms: Option<u64>,
    /// The model the provider served.
    pub served_model: Option<BoundedText<128>>,
    /// The upstream provider that served the call.
    pub served_provider: Option<BoundedText<64>>,
    /// Opaque reasoning state to replay into the next round.
    pub replay: Option<ReplayContent>,
    /// The assembled context size.
    pub context_bytes: u64,
    /// The `ModelCallStarted` event.
    pub started_seq: EventSeq,
    /// The `ModelCallCompleted` event.
    pub completed_seq: Option<EventSeq>,
}

/// One `tool_calls` row.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolCallRecord {
    /// The call.
    pub tool_call_id: ToolCallId,
    /// The turn.
    pub turn_id: TurnId,
    /// The round.
    pub round: u32,
    /// The ordinal within the round.
    pub ordinal: u32,
    /// The provider's call id.
    pub provider_call_id: BoundedText<128>,
    /// The tool.
    pub tool_name: BoundedText<64>,
    /// The effects.
    pub effects: EffectSet,
    /// The arguments.
    pub args: ArgsContent,
    /// The decision and its matched rule.
    pub decision: ToolDecision,
    /// The state.
    pub state: ToolCallState,
    /// The status once completed.
    pub status: Option<ToolStatus>,
    /// The exit code.
    pub exit_code: Option<i32>,
    /// The summary.
    pub summary: Option<BoundedText<4096>>,
    /// The output blob.
    pub output: Option<BlobRef>,
    /// The output preview.
    pub output_preview: Option<BoundedText<4096>>,
    /// Whether the output was truncated.
    pub output_truncated: bool,
    /// The diff; the row keeps its blob and counts.
    pub diff: Option<DiffSummary>,
    /// The duration.
    pub duration_ms: Option<u64>,
    /// The `ToolCallRequested` event.
    pub requested_seq: EventSeq,
    /// The `ToolCallStarted` event.
    pub started_seq: Option<EventSeq>,
    /// The `ToolCallCompleted` event.
    pub completed_seq: Option<EventSeq>,
}
debug_fields!(ToolCallRecord: tool_call_id, turn_id, round, ordinal, tool_name, decision, state, status);

/// One `approvals` row.
#[derive(Clone, Eq, PartialEq)]
pub struct ApprovalRecord {
    /// The approval.
    pub approval_id: ApprovalId,
    /// The waiting item.
    pub item_id: ItemId,
    /// The waiting turn.
    pub turn_id: TurnId,
    /// The waiting call.
    pub tool_call_id: ToolCallId,
    /// The tool.
    pub tool_name: BoundedText<64>,
    /// The effects.
    pub effects: EffectSet,
    /// A preview of the arguments.
    pub args_preview: BoundedText<2048>,
    /// The full arguments.
    pub args: Option<BlobRef>,
    /// The resolution; `None` while pending.
    pub resolution: Option<ApprovalResolution>,
    /// When it was requested.
    pub requested_at: Timestamp,
    /// When a timeout ends it.
    pub timeout_at: Option<Timestamp>,
    /// The `ApprovalRequested` event.
    pub requested_seq: EventSeq,
    /// The `ApprovalResolved` event.
    pub resolved_seq: Option<EventSeq>,
    /// When it was resolved.
    pub resolved_at: Option<Timestamp>,
    /// Who resolved it.
    pub resolved_by: Option<Actor>,
    /// A denial's reason.
    pub deny_reason: Option<BoundedText<512>>,
}
debug_fields!(ApprovalRecord: approval_id, item_id, turn_id, tool_call_id, tool_name, resolution, resolved_by);

/// The `workspace` row of a prepared worktree; absent is `None`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceRecord {
    /// The worktree branch.
    pub branch: BoundedText<255>,
    /// The base revision.
    pub base_revision: GitRev,
    /// The head revision workspace actions moved it to.
    pub head_revision: Option<GitRev>,
    /// The `WorkspacePrepared` event.
    pub prepared_seq: EventSeq,
}

/// One `workspace_actions` row.
#[derive(Clone, Eq, PartialEq)]
pub struct WorkspaceActionRecord {
    /// The item.
    pub item_id: ItemId,
    /// The action.
    pub action: WorkspaceAction,
    /// Its attempt.
    pub attempt_id: AttemptId,
    /// How it ended.
    pub end: Option<WorkspaceActionEnd>,
    /// The exit code.
    pub exit_code: Option<i32>,
    /// The revision before.
    pub revision_before: Option<GitRev>,
    /// The revision after.
    pub revision_after: Option<GitRev>,
    /// The output blob.
    pub output: Option<BlobRef>,
    /// The output preview.
    pub output_preview: Option<BoundedText<4096>>,
    /// The diff.
    pub diff: Option<DiffSummary>,
    /// The duration.
    pub duration_ms: Option<u64>,
    /// The `WorkspaceActionStarted` event.
    pub started_seq: EventSeq,
    /// The `WorkspaceActionFinished` event.
    pub finished_seq: Option<EventSeq>,
}
debug_fields!(WorkspaceActionRecord: item_id, action, attempt_id, end, exit_code);
