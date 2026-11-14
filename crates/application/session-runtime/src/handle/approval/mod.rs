//! Approval control requests: answers and reads (S3-1 §2.9, S3-2 §3.6).
use crate::prelude::*;

use session::{
    ApprovalDecision, ApprovalRecord,
    re_exports::{ApprovalId, ApprovalOutcome, EventSeq, IdempotencyKey},
};
use tokio::sync::oneshot;
use work_queue::Actor;

use super::{Control, SessionHandle, receive, send};
use crate::Inbox;

/// Answer a pending approval (control inbox).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RespondApprovalRequest {
    /// The approval.
    pub approval: ApprovalId,
    /// Approve, with an optional rule to remember, or deny.
    pub decision: ApprovalDecision,
    /// Who answers; set by the endpoint from the connection.
    pub by: Actor,
    /// The idempotency key.
    pub key: IdempotencyKey,
}

/// A committed answer: this one, or a replay of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApprovalResponded {
    /// The approval.
    pub approval: ApprovalId,
    /// `approved` or `denied`.
    pub outcome: ApprovalOutcome,
    /// Who answered.
    pub by: Actor,
    /// The `ApprovalResolved` event.
    pub resolved_seq: EventSeq,
    /// The key was seen before with the same answer.
    pub replayed: bool,
}

impl SessionHandle {
    /// Answers a pending approval; the first writer wins (S3-1 §2.9).
    ///
    /// One transaction commits `ApprovalResolved`, the row update and, with a remembered
    /// rule, `AllowRuleAdded`; the waiting turn then resumes.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `IdempotencyConflict`, `NotFound{Approval}`,
    /// `ApprovalResolved{outcome, by}` when another answer, a Stop, a timeout or a
    /// restart resolved it first (the row is unchanged), `Session` with
    /// `LimitExceeded` for too many rules, and store failures as for `enqueue`.
    pub async fn respond_approval(
        &self,
        request: RespondApprovalRequest,
    ) -> Result<ApprovalResponded, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::RespondApproval(Box::new(request), reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// Reads one approval row in any state, for `ListApprovals`.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, and store read failures. An unknown approval is `None`.
    pub async fn approval(&self, approval: ApprovalId) -> Result<Option<ApprovalRecord>, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::ReadApproval(approval, reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }
}
