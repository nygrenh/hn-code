//! Tool and approval kinds (0x0200-0x02FF).
use crate::prelude::*;

use id_base::{ApprovalId, AttemptId, RuleId, ToolCallId, TurnId};
use integrity_base::{BlobDigest, EnvironmentIdentity};
use time_base::Timestamp;

use crate::{
    ApprovalOutcome, ApprovalScope, ArgsContent, BlobRef, BoundedText, BoundedVec, ChildDigest,
    DiffSummary, EffectSet, Effects, PolicyDecision, SeenFilesUpdate, ToolCapture, ToolDeadline,
    ToolOrigin, ToolResult, ToolStatus, ToolSubject,
};

event_body!(
    /// `0x0200`: the model proposed a tool call; `decision` is the policy result.
    ToolCallRequested {
        turn_id: TurnId,
        tool_call_id: ToolCallId,
        round: u32,
        origin: ToolOrigin,
        tool_name: BoundedText<64>,
        effects: EffectSet,
        args: ArgsContent,
        subject: ToolSubject,
        #[serde(with = "crate::serde_with::blob_digest")]
        args_digest: BlobDigest,
        args_size: u64,
        #[serde(with = "crate::serde_with::option_environment")]
        environment: Option<EnvironmentIdentity>,
        decision: PolicyDecision,
        matched_rule: Option<RuleId>,
    }
);

event_body!(
    /// `0x0201`: a tool call is about to run (the pre-effect record).
    ToolCallStarted {
        turn_id: TurnId,
        tool_call_id: ToolCallId,
        attempt_id: AttemptId,
        deadline_ms: u64,
        deadline_class: ToolDeadline,
        #[serde(with = "crate::serde_with::option_environment")]
        environment: Option<EnvironmentIdentity>,
    }
);

event_body!(
    /// `0x0202`: a tool call ended.
    ToolCallCompleted {
        turn_id: TurnId,
        tool_call_id: ToolCallId,
        status: ToolStatus,
        exit_code: Option<i32>,
        summary: BoundedText<4096>,
        output: Option<BlobRef>,
        output_preview: BoundedText<4096>,
        output_truncated: bool,
        diff: Option<DiffSummary>,
        duration_ms: Option<u64>,
        partial_effects: Effects,
        child_digest: Option<ChildDigest>,
        capture: Option<ToolCapture>,
        result: Option<ToolResult>,
        store_manifest: Option<BlobRef>,
        seen_files: SeenFilesUpdate,
        #[serde(with = "crate::serde_with::option_environment")]
        environment: Option<EnvironmentIdentity>,
    }
);

event_body!(
    /// `0x0210`: a tool call awaits approval.
    ApprovalRequested {
        approval_id: ApprovalId,
        turn_id: TurnId,
        tool_call_id: ToolCallId,
        tool_name: BoundedText<64>,
        effects: EffectSet,
        args_preview: BoundedText<2048>,
        args: Option<BlobRef>,
        #[serde(with = "crate::serde_with::blob_digest")]
        args_digest: BlobDigest,
        args_size: u64,
        #[serde(with = "crate::serde_with::option_environment")]
        environment: Option<EnvironmentIdentity>,
        remember_scopes: BoundedVec<ApprovalScope, 3>,
        #[serde(with = "crate::serde_with::option_timestamp")]
        timeout_at: Option<Timestamp>,
        /// What the call would change, when that is known and not too large.
        proposed_diff: Option<DiffSummary>,
    }
);

event_body!(
    /// `0x0211`: an approval was resolved (first writer wins).
    ApprovalResolved {
        approval_id: ApprovalId,
        turn_id: TurnId,
        tool_call_id: ToolCallId,
        outcome: ApprovalOutcome,
        reason: Option<BoundedText<512>>,
        remember_rule_id: Option<RuleId>,
    }
);
