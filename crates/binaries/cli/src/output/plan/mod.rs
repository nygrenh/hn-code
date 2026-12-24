//! JSON of a plan and of a decision on it.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{PlanDecision, PlanStanding, PlanStart, PlanView, SessionView};
use serde_json::{Value, json};

use super::actor;

pub(crate) fn plan(view: &SessionView, plan: &PlanView) -> Value {
    let standing = view.plan_standing(plan.id);
    let replaced_by = match standing {
        Some(PlanStanding::Superseded { by }) => Some(by.to_string()),
        Some(PlanStanding::Proposed | PlanStanding::Accepted | PlanStanding::Rejected) | None => {
            None
        }
    };
    let decision = plan.decision.map(|made| {
        let mut value = plan_decision(made.decision);
        if let Some(value) = value.as_object_mut() {
            value.insert("by".into(), actor(made.by));
            value.insert("at".into(), json!(made.at.to_string()));
        }
        value
    });
    json!({
        "id": plan.id.to_string(),
        "turn": plan.turn.to_string(),
        "revises": plan.revises.map(|plan| plan.to_string()),
        "version": plan.version,
        "title": plan.title,
        "body": plan.body,
        "proposed_at": plan.proposed_at.to_string(),
        "state": standing.map(standing_name),
        "can_answer_now": client_present::plan_waiting(view).is_some_and(|it| it.id == plan.id),
        "replaced_by": replaced_by,
        "decision": decision,
        "carried_out_by": plan.carried_by.iter().map(ToString::to_string).collect::<Vec<_>>(),
    })
}

/// `null` in the output stands for a plan outside the active branch.
const fn standing_name(standing: PlanStanding) -> &'static str {
    match standing {
        PlanStanding::Proposed => "proposed",
        PlanStanding::Accepted => "accepted",
        PlanStanding::Rejected => "rejected",
        PlanStanding::Superseded { .. } => "superseded",
    }
}

pub(crate) fn plan_decision(decision: PlanDecision) -> Value {
    match decision {
        PlanDecision::Accepted { start, item } => {
            let start = match start {
                PlanStart::Continue => "here",
                PlanStart::Fresh => "fresh",
                PlanStart::Unknown(_) => "unknown",
            };
            json!({ "answer": "accepted", "start": start, "item": item.to_string() })
        }
        PlanDecision::Rejected => json!({ "answer": "rejected" }),
    }
}
