//! Answers to plans: one transaction decides, switches the mode and queues the work.
use crate::prelude::*;

use session::{
    ConflictCurrent, IdempotencyOutcome, IdempotencyRecord, PlanAnswer, PlanChoice, PlanConflict,
    PlanDecision, PlanStanding, plan_digest,
    re_exports::{Attribution, ItemId, PlanId},
};

use crate::{PlanOutcome, PlanRefusal, PlanResponded, RespondPlanRequest, RuntimeEntity, ids};

use super::{SessionActor, now, work::Seen};

impl SessionActor {
    pub(super) async fn respond_plan(
        &mut self,
        request: RespondPlanRequest,
    ) -> Result<PlanResponded, Error> {
        self.ensure_open()?;
        let RespondPlanRequest { answer, by, key } = request;
        let plan = answer.plan;
        let digest = plan_digest(&answer);
        let reference = match self.check_key(by, key, digest).await? {
            Seen::Replay(item) => {
                return Ok(PlanResponded {
                    plan,
                    decision: decision(&answer, item)?,
                    replayed: true,
                });
            }
            Seen::New(reference) => reference,
        };
        let at = now()?;
        let start_item = ids::item_id()?;
        let item_id = match answer.choice {
            PlanChoice::Accept { .. } => Some(start_item),
            PlanChoice::Reject => None,
        };
        let outcome = IdempotencyOutcome::new(Vec::new())
            .map_err(|source| Error::session(source, "idempotency outcome rejected"))?;
        let record = IdempotencyRecord {
            reference,
            command_kind: session::CommandKindText::DecidePlan,
            digest,
            item_id,
            outcome,
            created_at: at,
        };
        let planned = self
            .session
            .respond_plan(
                &answer,
                start_item,
                Attribution { by, at },
                Some(record),
                &mut self.ids,
            )
            .map_err(|error| self.plan_refused(plan, error))?;
        self.commit(planned).await?;
        Ok(PlanResponded {
            plan,
            decision: decision(&answer, item_id)?,
            replayed: false,
        })
    }

    /// Names the reason of a refused answer; a refusal never stops the actor.
    fn plan_refused(&self, plan: PlanId, error: session::Error) -> Error {
        let reason = match error.kind() {
            session::ErrorKind::NotFound { .. } => {
                return session_runtime_err!(
                    NotFound {
                        entity: RuntimeEntity::Plan
                    },
                    "no such plan"
                );
            }
            session::ErrorKind::Conflict {
                current: ConflictCurrent::Plan(reason),
                ..
            } => match reason {
                PlanConflict::Decided => self.decided(plan),
                PlanConflict::Superseded => PlanRefusal::Superseded,
                PlanConflict::LeafMoved => PlanRefusal::LeafMoved,
                PlanConflict::TurnRunning => PlanRefusal::TurnRunning,
                PlanConflict::LaneNotEmpty => PlanRefusal::LaneNotEmpty,
            },
            _ => return Error::session(error, "plan answer rejected"),
        };
        session_runtime_err!(PlanRefused { reason }, "the plan cannot be answered now")
    }

    /// The decision that closed `plan` on the active branch.
    fn decided(&self, plan: PlanId) -> PlanRefusal {
        let outcome = match self.session.plan_standing(plan) {
            Some(PlanStanding::Rejected) => PlanOutcome::Rejected,
            _ => PlanOutcome::Accepted,
        };
        let latest = self.session.state().tree().plan_decision(plan);
        let by = latest
            .filter(|latest| {
                let accepted = matches!(latest.decision, PlanDecision::Accepted { .. });
                accepted == (outcome == PlanOutcome::Accepted)
            })
            .map(|latest| latest.decided_by);
        PlanRefusal::Decided { outcome, by }
    }
}

/// The decision `answer` stands for, with the item its key is stored with.
fn decision(answer: &PlanAnswer, item: Option<ItemId>) -> Result<PlanDecision, Error> {
    match (&answer.choice, item) {
        (PlanChoice::Accept { start, .. }, Some(item)) => Ok(PlanDecision::Accepted {
            start: *start,
            item,
        }),
        (PlanChoice::Reject, None) => Ok(PlanDecision::Rejected),
        _ => Err(session_runtime_err!(
            Internal,
            "a plan answer record names the item it queued"
        )),
    }
}
