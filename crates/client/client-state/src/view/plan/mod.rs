//! Plans of a session: what the model proposed, what was decided and what holds now.
use crate::prelude::*;

use std::sync::Arc;

use id_base::{ItemId, PlanId, ToolCallId, TurnId};
use time_base::Timestamp;

use super::codes::{PlanOutcome, PlanStart};
use super::session::{Actor, SessionView};

/// One plan. Its text never changes; a revision is another plan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanView {
    /// The plan.
    pub id: PlanId,
    /// The turn that proposed it.
    pub turn: TurnId,
    /// The script that handed it in.
    pub call: ToolCallId,
    /// The plan it replaces.
    pub revises: Option<PlanId>,
    /// Its place in the chain of revisions, from 1.
    pub version: u32,
    /// Title.
    pub title: String,
    /// The whole plan as Markdown.
    pub body: String,
    /// When it was proposed.
    pub proposed_at: Timestamp,
    /// The latest decision; [`SessionView::plan_standing`] says whether it still holds.
    pub decision: Option<PlanDecisionView>,
    /// Turns that carry it out, on any branch.
    pub carried_by: Vec<TurnId>,
}

/// A user's decision on a plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanDecisionView {
    /// What was decided.
    pub decision: PlanDecision,
    /// Who decided.
    pub by: Actor,
    /// The active leaf it was decided on.
    pub leaf: TurnId,
    /// Sequence of the decision.
    pub seq: u64,
    /// When.
    pub at: Timestamp,
}

/// Accepted or rejected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanDecision {
    /// The plan is to be carried out.
    Accepted {
        /// Where the work starts.
        start: PlanStart,
        /// The queue item that carries it out.
        item: ItemId,
    },
    /// The plan is not to be carried out.
    Rejected,
}

/// Where a plan stands on the active branch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanStanding {
    /// It waits for an answer.
    Proposed,
    /// Its work waits to start, runs or ran.
    Accepted,
    /// The user said no; it can still be accepted.
    Rejected,
    /// A newer plan on the branch took its place.
    Superseded {
        /// The newest plan.
        by: PlanId,
    },
}

/// The plan the master last named as waiting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WaitingPlanView {
    /// The plan.
    pub plan: PlanId,
    /// The head this was true at.
    pub as_of_seq: u64,
}

/// Every plan of a session, in the order they were proposed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlansView {
    /// The plans of all branches.
    pub all: Vec<Arc<PlanView>>,
    /// What the master last said waits for an answer.
    pub waiting: Option<WaitingPlanView>,
}

/// An answer to a plan. The user picks the start; there is no default.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlanAnswer {
    /// Carry it out.
    Accept {
        /// In the same conversation or a fresh one.
        start: PlanStart,
        /// Something to add for the model.
        note: Option<String>,
    },
    /// Do not carry it out.
    Reject,
}

/// Why a plan cannot be answered now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanRefusal {
    /// It was decided already.
    Decided {
        /// How.
        outcome: PlanOutcome,
        /// Who decided, when known.
        by: Option<Actor>,
    },
    /// A newer plan replaced it.
    Superseded,
    /// The conversation moved on since the user looked.
    LeafMoved,
    /// A turn is running.
    TurnRunning,
    /// Other work waits in the queue.
    LaneNotEmpty,
}

/// The master took this client's answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanRespondedView {
    /// The plan.
    pub plan: PlanId,
    /// What was recorded.
    pub decision: PlanDecision,
}

impl PlansView {
    /// The plan with `id`, on any branch.
    pub fn get(&self, id: PlanId) -> Option<&PlanView> {
        self.all.iter().find(|plan| plan.id == id).map(Arc::as_ref)
    }
}

impl SessionView {
    /// The newest plan on the active branch, whatever became of it.
    pub fn current_plan(&self) -> Option<&PlanView> {
        self.plans
            .all
            .iter()
            .rev()
            .find(|plan| self.is_on_active_path(plan.turn))
            .map(Arc::as_ref)
    }

    /// Where `plan` stands on the active branch; `None` when it is not on it.
    ///
    /// For display only: the master alone decides whether an answer is allowed.
    pub fn plan_standing(&self, plan: PlanId) -> Option<PlanStanding> {
        let view = self.plans.get(plan)?;
        if !self.is_on_active_path(view.turn) {
            return None;
        }
        let newest = self.current_plan()?;
        if newest.id != plan {
            return Some(PlanStanding::Superseded { by: newest.id });
        }
        if view.carried_by.iter().any(|t| self.is_on_active_path(*t)) {
            return Some(PlanStanding::Accepted);
        }
        Some(match view.decision {
            None => PlanStanding::Proposed,
            Some(PlanDecisionView {
                decision: PlanDecision::Rejected,
                ..
            }) => PlanStanding::Rejected,
            Some(PlanDecisionView {
                decision: PlanDecision::Accepted { item, .. },
                seq,
                ..
            }) if self.start_waits(view, item, seq) => PlanStanding::Accepted,
            Some(_) => PlanStanding::Proposed,
        })
    }

    /// Whether the accepted start `item` is still to run: no event tells of a start that was
    /// cancelled, so the master's word that the plan waits again ends it.
    fn start_waits(&self, plan: &PlanView, item: ItemId, decided_seq: u64) -> bool {
        let ran = plan
            .carried_by
            .iter()
            .filter_map(|turn| self.turn(*turn))
            .any(|turn| turn.item_id == item);
        let waits_again = self
            .plans
            .waiting
            .is_some_and(|it| it.plan == plan.id && it.as_of_seq >= decided_seq);
        !ran && !waits_again
    }
}
