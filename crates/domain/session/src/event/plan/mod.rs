//! Plan kinds: proposed and decided.
use crate::prelude::*;

use event_records as records;
use id_base::{PlanId, ToolCallId, TurnId};

use crate::{
    PlanDecision, PlanDraft,
    convert::{start_from_record, start_to_record},
    event::empty_ext,
};

/// A script handed in a plan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanProposed {
    /// The plan.
    pub plan_id: PlanId,
    /// The turn.
    pub turn_id: TurnId,
    /// The script, which completes right after this event.
    pub tool_call_id: ToolCallId,
    /// The plan it is a new version of.
    pub revises: Option<PlanId>,
    /// Its text.
    pub draft: PlanDraft,
}

impl TryFrom<records::PlanProposed> for PlanProposed {
    type Error = Error;

    fn try_from(body: records::PlanProposed) -> Result<Self, Error> {
        let draft = PlanDraft::new(body.title.as_str(), body.body.as_str()).map_err(|source| {
            session_err!(
                InvalidEvent { field: "plan" },
                "a stored plan has no text",
                source
            )
        })?;
        Ok(Self {
            plan_id: body.plan_id,
            turn_id: body.turn_id,
            tool_call_id: body.tool_call_id,
            revises: body.revises_plan_id,
            draft,
        })
    }
}

impl TryFrom<PlanProposed> for records::PlanProposed {
    type Error = Error;

    fn try_from(event: PlanProposed) -> Result<Self, Error> {
        let (title, body) = event.draft.into_parts();
        Ok(Self {
            plan_id: event.plan_id,
            turn_id: event.turn_id,
            tool_call_id: event.tool_call_id,
            revises_plan_id: event.revises,
            title,
            body,
            ext: empty_ext(),
        })
    }
}

/// A user accepted or rejected a plan. The record's actor made the decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanDecided {
    /// The plan.
    pub plan_id: PlanId,
    /// The active leaf it was made on.
    pub leaf_turn_id: TurnId,
    /// The decision.
    pub decision: PlanDecision,
}

impl TryFrom<records::PlanDecided> for PlanDecided {
    type Error = Error;

    fn try_from(body: records::PlanDecided) -> Result<Self, Error> {
        let decision = match (body.decision, body.start, body.start_item_id) {
            (records::PlanDecision::Accepted, Some(start), Some(item)) => PlanDecision::Accepted {
                start: start_from_record(start)?,
                item,
            },
            (records::PlanDecision::Rejected, None, None) => PlanDecision::Rejected,
            _ => {
                return Err(session_err!(
                    InvalidEvent { field: "decision" },
                    "a start goes with an accepted plan only"
                ));
            }
        };
        Ok(Self {
            plan_id: body.plan_id,
            leaf_turn_id: body.leaf_turn_id,
            decision,
        })
    }
}

impl TryFrom<PlanDecided> for records::PlanDecided {
    type Error = Error;

    fn try_from(event: PlanDecided) -> Result<Self, Error> {
        let (decision, start, start_item_id) = match event.decision {
            PlanDecision::Accepted { start, item } => (
                records::PlanDecision::Accepted,
                Some(start_to_record(start)),
                Some(item),
            ),
            PlanDecision::Rejected => (records::PlanDecision::Rejected, None, None),
        };
        Ok(Self {
            plan_id: event.plan_id,
            leaf_turn_id: event.leaf_turn_id,
            decision,
            start,
            start_item_id,
            ext: empty_ext(),
        })
    }
}
