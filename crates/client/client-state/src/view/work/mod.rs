//! Presentation-independent summaries of active work and attention.
use crate::prelude::*;

use id_base::{ApprovalId, SummaryId, TurnId};
use time_base::Timestamp;

use super::{AttentionState, AttentionView, SessionView, SummaryState, TurnPhase, TurnState};

/// Current progress of a running turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkStatus {
    /// The running turn.
    pub turn: TurnId,
    /// The summary the turn writes now. `phase`, `ahead` and `since` are its own then.
    pub summary: Option<SummaryId>,
    /// Latest reported phase.
    pub phase: Option<TurnPhase>,
    /// Requests before this one while it is queued for the model.
    pub ahead: Option<u32>,
    /// Latest reported model round.
    pub round: u16,
    /// When this phase and round were first observed.
    pub since: Timestamp,
    /// Oldest unanswered approval in the running turn.
    pub waiting_on: Option<ApprovalId>,
}

impl WorkStatus {
    /// Finds the current running turn and its oldest unanswered approval.
    pub fn of(session: &SessionView) -> Option<Self> {
        let (turn, phase, ahead, round, since) =
            session
                .turns
                .iter()
                .rev()
                .find_map(|turn| match turn.state {
                    TurnState::Running {
                        phase,
                        ahead,
                        round,
                        since,
                    } => Some((turn, phase, ahead, round, since)),
                    TurnState::Finished(_) => None,
                })?;
        let waiting_on = session
            .pending_approvals()
            .find(|(owner, ..)| owner.id == turn.id)
            .map(|(_, _, approval)| approval.id);
        let run = session.summaries.running();
        let run = run.filter(|run| run.place.turn == turn.id && run.place.before_round.is_some());
        if let Some((run, phase, ahead)) = run.and_then(|run| match run.state {
            SummaryState::Running { phase, ahead } => Some((run, phase, ahead)),
            _ => None,
        }) {
            return Some(Self {
                turn: turn.id,
                summary: Some(run.id),
                phase,
                ahead,
                round,
                since: run.started_at,
                waiting_on,
            });
        }
        Some(Self {
            turn: turn.id,
            summary: None,
            phase,
            ahead,
            round,
            since,
            waiting_on,
        })
    }
}

/// Counts of sessions in each attention state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AttentionSummary {
    /// Sessions waiting for approval.
    pub awaiting_approval: usize,
    /// Sessions waiting for the choice who writes a summary.
    pub awaiting_choice: usize,
    /// Sessions whose plan waits for an answer.
    pub plan_ready: usize,
    /// Sessions whose latest turn finished successfully.
    pub finished: usize,
    /// Sessions whose latest turn failed.
    pub failed: usize,
    /// Sessions with work interrupted by a restart.
    pub interrupted: usize,
    /// Entries whose state is unknown to this build.
    pub unknown: usize,
}

impl AttentionSummary {
    /// Counts every entry in the feed, omitting sessions with no attention.
    pub fn of(view: &AttentionView) -> Self {
        let mut summary = Self::default();
        for entry in &view.entries {
            match entry.state {
                AttentionState::None => {}
                AttentionState::AwaitingApproval { .. } => summary.awaiting_approval += 1,
                AttentionState::AwaitingChoice { .. } => summary.awaiting_choice += 1,
                AttentionState::PlanReady { .. } => summary.plan_ready += 1,
                AttentionState::TurnFinished { .. } => summary.finished += 1,
                AttentionState::TurnFailed { .. } => summary.failed += 1,
                AttentionState::Interrupted { .. } => summary.interrupted += 1,
                AttentionState::Unknown(_) => summary.unknown += 1,
            }
        }
        summary
    }
}
