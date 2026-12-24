//! Answers to plans.
use crate::prelude::*;

use session::{
    PlanAnswer, PlanDecision,
    re_exports::{IdempotencyKey, PlanId},
};
use tokio::sync::oneshot;
use work_queue::Actor;

use super::{Control, SessionHandle, receive, send};
use crate::Inbox;

/// Answer a plan (control inbox).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RespondPlanRequest {
    /// The plan, the leaf the user saw and the answer.
    pub answer: PlanAnswer,
    /// Who answers; set by the endpoint from the connection.
    pub by: Actor,
    /// The idempotency key.
    pub key: IdempotencyKey,
}

/// A committed answer: this one, or a replay of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanResponded {
    /// The plan.
    pub plan: PlanId,
    /// The decision, with the item that carries an accepted plan out.
    pub decision: PlanDecision,
    /// The key was seen before with the same answer.
    pub replayed: bool,
}

/// Why a plan cannot be answered now. Nothing was changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanRefusal {
    /// Someone decided before.
    Decided {
        /// What they decided.
        outcome: PlanOutcome,
        /// Who decided; `None` when a later decision on another branch replaced the record.
        by: Option<Actor>,
    },
    /// A newer plan replaced it.
    Superseded,
    /// The conversation went on, or shows another branch.
    LeafMoved,
    /// A turn is running.
    TurnRunning,
    /// Other work waits in the turn lane.
    LaneNotEmpty,
}

/// What was decided about a plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanOutcome {
    /// It is being carried out, or was.
    Accepted,
    /// It was put aside.
    Rejected,
}

impl SessionHandle {
    /// Answers a plan on the active branch; the first writer wins.
    ///
    /// One transaction commits `PlanDecided` and, for an accepted plan, the switch to
    /// "Do the work" and the queued item that carries it out.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `Archived`, `IdempotencyConflict`, `NotFound{Plan}`,
    /// `PlanRefused` with the reason when the plan is closed or the session is not idle at
    /// the expected leaf, and store failures as for `enqueue`. Nothing changes on error.
    pub async fn respond_plan(&self, request: RespondPlanRequest) -> Result<PlanResponded, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::RespondPlan(Box::new(request), reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }
}
