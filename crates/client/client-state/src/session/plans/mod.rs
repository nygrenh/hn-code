//! Projects plans, their decisions and the context usage into the view.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use event_log::EncodedRecord;
use event_records::{PlanDecided, PlanDecision as RecordDecision, PlanProposed};
use id_base::{PlanId, TurnId};
use protocol::ContextUsageW;

use super::SessionModel;
use crate::view::{
    IntegrityFailure, PlanDecision, PlanDecisionView, PlanStart, PlanView, SessionChange,
};
use crate::wire::{events::actor_view, usage::context_usage};

impl SessionModel {
    pub(super) fn plan_proposed(
        &mut self,
        record: &EncodedRecord,
        body: PlanProposed,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        self.require_turn(body.turn_id, seq)?;
        let plans = &mut self.view.plans;
        let version = match body.revises_plan_id {
            None => 1,
            Some(revised) => plans
                .get(revised)
                .ok_or_else(|| Self::invalid(seq))?
                .version
                .saturating_add(1),
        };
        if plans.get(body.plan_id).is_some() {
            return Err(Self::invalid(seq));
        }
        plans.all.push(Arc::new(PlanView {
            id: body.plan_id,
            turn: body.turn_id,
            call: body.tool_call_id,
            revises: body.revises_plan_id,
            version,
            title: body.title.into_string(),
            body: body.body.into_string(),
            proposed_at: header.occurred_at(),
            decision: None,
            carried_by: Vec::new(),
        }));
        changes.push(SessionChange::PlanProposed {
            turn: body.turn_id,
            plan: body.plan_id,
        });
        Ok(())
    }

    pub(super) fn plan_decided(
        &mut self,
        record: &EncodedRecord,
        body: &PlanDecided,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        self.require_turn(body.leaf_turn_id, seq)?;
        let decision = match (body.decision, body.start, body.start_item_id) {
            (RecordDecision::Accepted, Some(start), Some(item)) => PlanDecision::Accepted {
                start: PlanStart::from_code(start.code()),
                item,
            },
            (RecordDecision::Rejected, None, None) => PlanDecision::Rejected,
            _ => return Err(Self::invalid(seq)),
        };
        self.plan_mut(body.plan_id, seq)?.decision = Some(PlanDecisionView {
            decision,
            by: actor_view(header.actor()),
            leaf: body.leaf_turn_id,
            seq,
            at: header.occurred_at(),
        });
        changes.push(SessionChange::PlanDecided(body.plan_id));
        Ok(())
    }

    /// `turn` carries `plan` out.
    pub(super) fn plan_carried(
        &mut self,
        plan: PlanId,
        turn: TurnId,
        seq: u64,
    ) -> Result<(), IntegrityFailure> {
        self.plan_mut(plan, seq)?.carried_by.push(turn);
        Ok(())
    }

    fn plan_mut(&mut self, plan: PlanId, seq: u64) -> Result<&mut PlanView, IntegrityFailure> {
        self.view
            .plans
            .all
            .iter_mut()
            .find(|view| view.id == plan)
            .map(Arc::make_mut)
            .ok_or_else(|| Self::invalid(seq))
    }

    pub(crate) fn apply_usage(&mut self, usage: ContextUsageW) {
        self.view.context = Some(Box::new(context_usage(usage)));
    }
}
