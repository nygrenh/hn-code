//! Approvals (0x05xx, S3-2 §3.6).
use crate::prelude::*;

use id_base::{ApprovalId, IdempotencyKey, SessionId, ToolCallId, TurnId};
use serde::{Deserialize, Serialize};

use crate::types::{
    AllowRuleSpecW, ApprovalFilter, ApprovalOutcome, ApprovalState, BlobRefW, MAX_PREVIEW,
    Replayed, ToolEffect, UnixMillis, WireActor, name,
};
use crate::validate::{count, list, range, text};

const MAX_DENY_REASON: usize = 1_024;
const MAX_APPROVALS: u16 = 64;
const MAX_EFFECTS: usize = 8;

/// The answer to an approval. Variant order is append-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Decision {
    /// Run the tool call.
    Approve,
    /// Refuse it.
    Deny {
        /// Reason shown to the model, at most 1024 bytes.
        reason: String,
    },
}

/// Answers a pending approval; first writer wins (0x0501).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RespondApproval {
    /// The session.
    pub session_id: SessionId,
    /// The approval.
    pub approval_id: ApprovalId,
    /// The answer.
    pub decision: Decision,
    /// A rule to add so similar calls run without asking.
    pub remember: Option<AllowRuleSpecW>,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for RespondApproval {
    fn validate(&self) -> Result<(), Error> {
        if let Decision::Deny { reason } = &self.decision {
            text("reason", reason, 0, MAX_DENY_REASON)?;
        }
        self.remember.validate()
    }
}

/// Answer to `RespondApproval` (0x0502).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalResponded {
    /// The approval.
    pub approval_id: ApprovalId,
    /// How it was resolved.
    pub outcome: ApprovalOutcome,
    /// The responder.
    pub by: WireActor,
    /// Sequence of the `ApprovalResolved` event.
    pub resolved_seq: u64,
    /// Replay marker.
    pub replayed: Replayed,
}

/// Lists approvals; `session_id: None` = pending in all sessions (0x0503).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListApprovals {
    /// Restrict to one session.
    pub session_id: Option<SessionId>,
    /// Which approvals.
    pub state: ApprovalFilter,
    /// Result count, 1..64.
    pub limit: u16,
}

impl Validate for ListApprovals {
    fn validate(&self) -> Result<(), Error> {
        range("limit", self.limit, 1, MAX_APPROVALS)
    }
}

/// One approval in a listing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalSummaryW {
    /// The session.
    pub session_id: SessionId,
    /// The approval.
    pub approval_id: ApprovalId,
    /// The turn.
    pub turn_id: TurnId,
    /// The tool call.
    pub tool_call_id: ToolCallId,
    /// Tool name, at most 64 bytes.
    pub tool: String,
    /// Declared effects, at most 8.
    pub effects: Vec<ToolEffect>,
    /// Argument preview, at most 2048 bytes.
    pub args_preview: String,
    /// Full arguments when they did not fit inline.
    pub args: Option<BlobRefW>,
    /// Request time.
    pub requested_at_ms: UnixMillis,
    /// State.
    pub state: ApprovalState,
    /// Resolver.
    pub by: Option<WireActor>,
}

impl Validate for ApprovalSummaryW {
    fn validate(&self) -> Result<(), Error> {
        name("tool", &self.tool)?;
        count("effects", self.effects.len(), 0, MAX_EFFECTS)?;
        text("args_preview", &self.args_preview, 0, MAX_PREVIEW)?;
        self.args.validate()
    }
}

/// Approval listing (0x0504).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalList {
    /// At most 64 approvals.
    pub approvals: Vec<ApprovalSummaryW>,
}

impl Validate for ApprovalList {
    fn validate(&self) -> Result<(), Error> {
        list("approvals", &self.approvals, 0, usize::from(MAX_APPROVALS))
    }
}

no_bounds!(ApprovalResponded);

wire_body! {
    RespondApproval => RESPOND_APPROVAL,
    ApprovalResponded => APPROVAL_RESPONDED,
    ListApprovals => LIST_APPROVALS,
    ApprovalList => APPROVAL_LIST,
}
