//! Proposing a plan and answering one.
use crate::prelude::*;

use id_base::{ItemId, PlanId, ToolCallId};
use work_queue::{
    Attribution, CarryOutPlan, Delivery, EnqueueCommand, ItemPayload, Lane, Mode, ProfileChoice,
    SetPolicy, TimeoutChoice, TurnOverrides, TurnPayload,
};

use crate::{
    ConflictCurrent, IdSource, IdempotencyRecord, PlanAnswer, PlanChoice, PlanConflict,
    PlanDecided, PlanDecision, PlanDraft, PlanHead, PlanProposed, PlanStanding, PlannedCommit,
    Session, convert::queue_error, failure::violated,
};

impl Session {
    /// Returns where a plan stands on the active branch; `None` when it is not on it.
    pub fn plan_standing(&self, plan: PlanId) -> Option<PlanStanding> {
        let starting = self.queue.items().any(|item| {
            matches!(item.payload(), ItemPayload::Turn(TurnPayload::CarryOutPlan(work))
                if work.plan == plan)
        });
        self.state.tree().standing(plan, starting)
    }

    /// Returns the plan of the active branch that waits for a decision.
    pub fn waiting_plan(&self) -> Option<&PlanHead> {
        let tree = self.state.tree();
        let newest = tree.newest_plan(tree.active_leaf()?)?;
        (self.plan_standing(newest.plan_id) == Some(PlanStanding::Proposed)).then_some(newest)
    }

    /// Builds the event of a plan the running script `tool_call_id` proposed.
    ///
    /// It goes right before the script's successful `ToolCallCompleted`, in the same commit.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Validation`] with `TurnNotRunning` without a running turn, and the errors
    /// of `ids`.
    pub fn plan_proposed(
        &self,
        tool_call_id: ToolCallId,
        draft: PlanDraft,
        ids: &mut dyn IdSource,
    ) -> Result<PlanProposed, Error> {
        let turn_id = self
            .state
            .running()
            .ok_or_else(|| violated(ValidationRule::TurnNotRunning))?
            .turn_id();
        Ok(PlanProposed {
            plan_id: ids.plan_id()?,
            turn_id,
            tool_call_id,
            revises: self.state.tree().revised_plan(turn_id),
            draft,
        })
    }

    /// Plans a user's answer to a plan.
    ///
    /// Accepting writes `PlanDecided`, `PolicySet` when the session is not in "Do the work"
    /// yet, and the queued item `start_item` that carries the plan out. Rejecting writes
    /// `PlanDecided` alone and ignores `start_item`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] for an unknown plan, [`ErrorKind::Conflict`] with
    /// [`ConflictCurrent::Plan`] when the plan is closed or the session is not idle at the
    /// expected leaf, and the errors of the queue, builder and `ids`.
    pub fn respond_plan(
        &self,
        answer: &PlanAnswer,
        start_item: ItemId,
        by: Attribution,
        idempotency: Option<IdempotencyRecord>,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        self.check_answer(answer)?;
        let mut builder = self.begin(by.at);
        let decided = |decision| PlanDecided {
            plan_id: answer.plan,
            leaf_turn_id: answer.expected_leaf,
            decision,
        };
        match &answer.choice {
            PlanChoice::Reject => {
                builder.event(ids.event_id()?, by.by, decided(PlanDecision::Rejected))?;
            }
            PlanChoice::Accept { start, note } => {
                let decision = PlanDecision::Accepted {
                    start: *start,
                    item: start_item,
                };
                builder.event(ids.event_id()?, by.by, decided(decision))?;
                let policy = self.state.policy();
                if policy.mode() != Mode::Agent {
                    let change = SetPolicy::new(
                        Some(Mode::Agent),
                        ProfileChoice::Keep,
                        TimeoutChoice::Keep,
                        Vec::new(),
                    )
                    .map_err(queue_error)?;
                    let event = policy.plan_set(None, &change, ids)?;
                    builder.event(ids.event_id()?, by.by, event)?;
                }
                let work = CarryOutPlan {
                    plan: answer.plan,
                    leaf: answer.expected_leaf,
                    start: *start,
                    note: note.clone(),
                };
                // The item keeps the accepted mode even if a mode change is moved before it.
                let overrides = TurnOverrides {
                    profile: None,
                    mode: Some(Mode::Agent),
                };
                let command = EnqueueCommand::new(
                    Lane::Turn,
                    ItemPayload::Turn(TurnPayload::CarryOutPlan(work)),
                    overrides,
                    Delivery::NextTurn,
                )
                .map_err(queue_error)?;
                builder.queue(
                    self.queue
                        .enqueue(start_item, &command, by)
                        .map_err(queue_error)?,
                );
            }
        }
        if let Some(record) = idempotency {
            builder.idempotency(record);
        }
        builder.finish()
    }

    fn check_answer(&self, answer: &PlanAnswer) -> Result<(), Error> {
        let tree = self.state.tree();
        if tree.plan(answer.plan).is_none() {
            return Err(session_err!(
                NotFound {
                    entity: SessionEntity::Plan
                },
                "no such plan"
            ));
        }
        match self.plan_standing(answer.plan) {
            None => return Err(conflict(PlanConflict::LeafMoved)),
            Some(PlanStanding::Superseded { .. }) => {
                return Err(conflict(PlanConflict::Superseded));
            }
            Some(PlanStanding::Accepted) => return Err(conflict(PlanConflict::Decided)),
            Some(PlanStanding::Rejected) if answer.choice == PlanChoice::Reject => {
                return Err(conflict(PlanConflict::Decided));
            }
            Some(PlanStanding::Rejected | PlanStanding::Proposed) => {}
        }
        if self.state.running().is_some() {
            return Err(conflict(PlanConflict::TurnRunning));
        }
        if !self.queue.lane_items(&Lane::Turn).is_empty() {
            return Err(conflict(PlanConflict::LaneNotEmpty));
        }
        if tree.active_leaf() != Some(answer.expected_leaf) {
            return Err(conflict(PlanConflict::LeafMoved));
        }
        Ok(())
    }
}

pub(super) fn conflict(reason: PlanConflict) -> Error {
    session_err!(
        Conflict {
            entity: SessionEntity::Plan,
            field: "decision",
            current: ConflictCurrent::Plan(reason)
        },
        "the plan cannot be answered now"
    )
}
