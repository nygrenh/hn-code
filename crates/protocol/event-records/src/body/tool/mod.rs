//! Tool and approval kinds (0x0200-0x02FF).
use crate::prelude::*;

use id_base::{ApprovalId, AttemptId, RuleId, ToolCallId, TurnId};
use time_base::Timestamp;

use crate::{
    ApprovalOutcome, ArgsContent, BlobRef, BoundedText, DiffSummary, EffectSet, Effects,
    PolicyDecision, ToolStatus,
};

event_body!(
    /// `0x0200`: the model proposed a tool call; `decision` is the policy result.
    ToolCallRequested {
        turn_id: TurnId,
        tool_call_id: ToolCallId,
        round: u32,
        ordinal: u32,
        provider_call_id: BoundedText<128>,
        tool_name: BoundedText<64>,
        effects: EffectSet,
        args: ArgsContent,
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
        #[serde(with = "crate::serde_with::option_timestamp")]
        timeout_at: Option<Timestamp>,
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
