//! The rules for plans: who may propose one, and when a decision counts.
use crate::prelude::*;

use event_records::{Content, ToolStatus};
use work_queue::Mode;

use crate::{
    PlanDecided, PlanDecision, PlanProposed, PlanStanding, SessionState, ToolDecision, ToolPhase,
    UserMessage, failure::violated,
};

/// A plan comes from a script that runs in "Plan first" and has not failed.
pub(super) fn check_proposed(state: &SessionState, event: &PlanProposed) -> Result<(), Error> {
    let running = super::running(state, event.turn_id)?;
    if running.mode() != Mode::Plan {
        return Err(violated(ValidationRule::PlanOutsidePlanMode));
    }
    let script = super::tool(running, event.tool_call_id)?;
    if script.decision != ToolDecision::Delegated
        || script.phase != ToolPhase::Running
        || script.aborted
        || script.open_children != 0
    {
        return Err(violated(ValidationRule::InvalidToolCallState));
    }
    let tree = state.tree();
    if tree.plan(event.plan_id).is_some() {
        return Err(violated(ValidationRule::DuplicatePlan));
    }
    if event.revises != tree.revised_plan(event.turn_id) {
        return Err(violated(ValidationRule::PlanMismatch));
    }
    Ok(())
}

/// Whether a completion ends the script that just proposed a plan, successfully.
pub(super) fn completes(event: &crate::ToolCallCompleted, call: id_base::ToolCallId) -> bool {
    event.tool_call_id == call && event.status == ToolStatus::Ok
}

/// A decision is made on the idle active leaf, on a plan that is still open there.
pub(super) fn check_decided(state: &SessionState, event: &PlanDecided) -> Result<(), Error> {
    let tree = state.tree();
    if tree.plan(event.plan_id).is_none() {
        return Err(violated(ValidationRule::UnknownPlan));
    }
    if state.running().is_some() || tree.active_leaf() != Some(event.leaf_turn_id) {
        return Err(violated(ValidationRule::NotIdleLeaf));
    }
    let open = match tree.standing(event.plan_id, false) {
        Some(PlanStanding::Proposed) => true,
        Some(PlanStanding::Rejected) => event.decision != PlanDecision::Rejected,
        Some(PlanStanding::Superseded { .. } | PlanStanding::Accepted) | None => false,
    };
    if open {
        Ok(())
    } else {
        Err(violated(ValidationRule::PlanNotOpen))
    }
}

/// Only a turn that carries out a plan may start without a word from the user.
pub(super) fn check_message(state: &SessionState, event: &UserMessage) -> Result<(), Error> {
    let empty = event.attachments.is_empty()
        && matches!(&event.content, Content::Inline(text) if text.is_empty());
    let planned = state
        .tree()
        .turn(event.turn_id)
        .is_some_and(|turn| turn.plan_id.is_some());
    if empty && !planned {
        return Err(violated(ValidationRule::EmptyUserMessage));
    }
    Ok(())
}
