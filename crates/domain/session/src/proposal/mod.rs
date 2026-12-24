//! Plans the model proposes, and what users decide about them.
//!
//! A plan never changes. Whether it is open, accepted or replaced depends on the branch it
//! is seen from, so [`PlanStanding`] is computed and never stored.
use crate::prelude::*;

use event_records::{BoundedText, EventSeq};
use id_base::{ItemId, PlanId, ToolCallId, TurnId};
use work_queue::{Actor, PlanNote, PlanStart};

/// Largest plan title in bytes.
pub const MAX_PLAN_TITLE_BYTES: usize = 200;
/// Largest plan in bytes. It fits in one event and is never a blob.
pub const MAX_PLAN_BYTES: usize = 24_576;

/// The title and text of a plan: neither is empty, both are within their bounds.
#[derive(Clone, Eq, PartialEq)]
pub struct PlanDraft {
    title: BoundedText<MAX_PLAN_TITLE_BYTES>,
    body: BoundedText<MAX_PLAN_BYTES>,
}

impl PlanDraft {
    /// Validates a plan.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidValue`] naming `plan_title` or `plan` when it is blank or too long.
    pub fn new(title: &str, body: &str) -> Result<Self, Error> {
        Ok(Self {
            title: bounded(title, "plan_title")?,
            body: bounded(body, "plan")?,
        })
    }

    /// Returns the title.
    pub fn title(&self) -> &str {
        self.title.as_str()
    }

    /// Returns the text, as Markdown.
    pub fn body(&self) -> &str {
        self.body.as_str()
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        BoundedText<MAX_PLAN_TITLE_BYTES>,
        BoundedText<MAX_PLAN_BYTES>,
    ) {
        (self.title, self.body)
    }
}

debug_fields!(PlanDraft:);

fn bounded<const MAX: usize>(text: &str, field: &'static str) -> Result<BoundedText<MAX>, Error> {
    if text.trim().is_empty() {
        return Err(session_err!(InvalidValue { field }, "a plan is blank"));
    }
    BoundedText::new(text)
        .map_err(|source| session_err!(InvalidValue { field }, "a plan is too long", source))
}

/// A stored plan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanRecord {
    /// The plan.
    pub plan_id: PlanId,
    /// The turn that proposed it.
    pub turn_id: TurnId,
    /// The plan it is a new version of.
    pub revises: Option<PlanId>,
    /// The script that proposed it.
    pub tool_call_id: ToolCallId,
    /// Its text.
    pub draft: PlanDraft,
    /// The event.
    pub proposed_seq: EventSeq,
}

impl PlanRecord {
    /// Returns the plan without its text.
    pub fn head(&self) -> PlanHead {
        PlanHead {
            plan_id: self.plan_id,
            turn_id: self.turn_id,
            revises: self.revises,
            title: self.draft.title.clone(),
            proposed_seq: self.proposed_seq,
        }
    }
}

/// A plan without its text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanHead {
    /// The plan.
    pub plan_id: PlanId,
    /// The turn that proposed it.
    pub turn_id: TurnId,
    /// The plan it is a new version of.
    pub revises: Option<PlanId>,
    /// Its title.
    pub title: BoundedText<MAX_PLAN_TITLE_BYTES>,
    /// The event.
    pub proposed_seq: EventSeq,
}

/// What a user decided about a plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanDecision {
    /// Carry it out.
    Accepted {
        /// What the model reads.
        start: PlanStart,
        /// The queued item that carries it out.
        item: ItemId,
    },
    /// Put it aside.
    Rejected,
}

/// A stored decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanDecisionRecord {
    /// The plan.
    pub plan_id: PlanId,
    /// The active leaf it was made on.
    pub leaf: TurnId,
    /// The decision.
    pub decision: PlanDecision,
    /// Who decided.
    pub decided_by: Actor,
    /// The event.
    pub decided_seq: EventSeq,
}

/// Where a plan stands on the active branch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanStanding {
    /// A later plan is on the branch.
    Superseded {
        /// The newest one.
        by: PlanId,
    },
    /// A turn on the branch carries it out, or is about to.
    Accepted,
    /// It was put aside.
    Rejected,
    /// It waits for a decision.
    Proposed,
}

/// A user's answer to a plan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanAnswer {
    /// The plan.
    pub plan: PlanId,
    /// The active leaf the user saw.
    pub expected_leaf: TurnId,
    /// The answer.
    pub choice: PlanChoice,
}

/// The two answers to a plan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlanChoice {
    /// Carry it out.
    Accept {
        /// What the model reads.
        start: PlanStart,
        /// What the user adds.
        note: Option<PlanNote>,
    },
    /// Put it aside.
    Reject,
}

/// Why an answer to a plan is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanConflict {
    /// Someone decided before; see [`TurnTree::plan_decision`](crate::TurnTree::plan_decision).
    Decided,
    /// A newer plan is on the branch.
    Superseded,
    /// The conversation moved on since the plan was shown.
    LeafMoved,
    /// A turn is running.
    TurnRunning,
    /// Something waits in the turn lane.
    LaneNotEmpty,
}
