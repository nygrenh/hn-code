//! Answers to plans (0x050D, 0x050E). Plans themselves arrive as session events.
use crate::prelude::*;

use id_base::{IdempotencyKey, ItemId, PlanId, SessionId, TurnId};
use serde::{Deserialize, Serialize};

use crate::msg::work::MAX_PLAN_NOTE;
use crate::types::{PlanStart, Replayed};
use crate::validate::opt_text;

/// The answer to a plan. Variant order is append-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum PlanAnswerW {
    /// Carry it out.
    Accept {
        /// After the conversation, or from the plan alone.
        start: PlanStart,
        /// What the user adds, 1..24576 bytes.
        note: Option<String>,
    },
    /// Put it aside.
    Reject,
}

/// Answers a plan; first writer wins (0x050D).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RespondPlan {
    /// The session.
    pub session_id: SessionId,
    /// The plan.
    pub plan_id: PlanId,
    /// The active leaf the user saw.
    pub expected_leaf: TurnId,
    /// The answer.
    pub answer: PlanAnswerW,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for RespondPlan {
    fn validate(&self) -> Result<(), Error> {
        match &self.answer {
            PlanAnswerW::Accept { note, .. } => opt_text("note", note.as_deref(), 1, MAX_PLAN_NOTE),
            PlanAnswerW::Reject => Ok(()),
        }
    }
}

/// A committed decision. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum PlanDecisionW {
    /// It is being carried out.
    Accepted {
        /// How the work starts.
        start: PlanStart,
        /// The queued item that carries it out.
        item_id: ItemId,
    },
    /// It was put aside.
    Rejected,
}

/// Answer to `RespondPlan` (0x050E).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanResponded {
    /// The plan.
    pub plan_id: PlanId,
    /// The decision.
    pub decision: PlanDecisionW,
    /// Replay marker.
    pub replayed: Replayed,
}

no_bounds!(PlanResponded);

wire_body! {
    RespondPlan => RESPOND_PLAN,
    PlanResponded => PLAN_RESPONDED,
}
