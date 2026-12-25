//! What a turn that was cut off may still commit: closing facts, and no script success.
use crate::prelude::*;

use session::{
    SessionEvent, ToolDecision,
    re_exports::{Effects, RecordEffects, ToolStatus},
};
use turn_engine::TurnFact;

use super::super::SessionActor;

impl SessionActor {
    /// Whether a Stop, a drain or a shutdown ended the running turn's admission.
    fn cut_off(&self) -> bool {
        !self.accepting
            || self
                .turn
                .as_ref()
                .is_none_or(|child| child.stop.is_some() || child.owner.token().is_cancelled())
    }

    /// Refuses facts that begin work once the turn was cut off.
    pub(super) fn check_open(&self, fact: &TurnFact) -> Result<(), Error> {
        let begins = matches!(
            fact,
            TurnFact::RoundStarted { .. }
                | TurnFact::ToolCallRequested { .. }
                | TurnFact::ApprovalRequested { .. }
                | TurnFact::ToolCallStarted { .. }
                | TurnFact::SummaryStarted(_)
        );
        if begins && self.cut_off() {
            return Err(session_runtime_err!(Unavailable, "the turn is ending"));
        }
        Ok(())
    }

    /// Accepts a script's success only while the turn runs and no steer waits: otherwise
    /// it closes cancelled without its store, keeping its output, its effects and what it saw. Once
    /// accepted, a later Stop does not change it.
    pub(super) fn settle_success(&self, event: &mut SessionEvent) {
        let SessionEvent::ToolCallCompleted(completed) = event else {
            return;
        };
        let Some(tool) = self
            .session
            .state()
            .running()
            .and_then(|running| running.tools().get(&completed.tool_call_id))
            .filter(|tool| tool.decision == ToolDecision::Delegated)
        else {
            return;
        };
        let steered = !self.session.queue().pending_steer().is_empty();
        if completed.status != ToolStatus::Ok || !(steered || self.cut_off()) {
            return;
        }
        completed.status = ToolStatus::Cancelled;
        completed.store_manifest = None;
        if tool.digest.world_changing_started
            || tool.digest.partial_effects == RecordEffects::Possible
        {
            completed.partial_effects = Effects::Possible;
        }
    }
}
