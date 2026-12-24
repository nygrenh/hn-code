//! Plans on the turn tree: which one a branch ends with, and where it stands there.
use crate::prelude::*;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use id_base::{PlanId, TurnId};
use work_queue::{Mode, PlanStart};

use crate::{PlanDecision, PlanDecisionRecord, PlanHead, PlanStanding, TurnTree};

/// Every plan and the latest decision on each. Clones share the maps.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Plans {
    heads: Arc<BTreeMap<PlanId, PlanHead>>,
    decisions: Arc<BTreeMap<PlanId, PlanDecisionRecord>>,
}

impl TurnTree {
    /// Returns one plan, without its text.
    pub fn plan(&self, plan: PlanId) -> Option<&PlanHead> {
        self.plans.heads.get(&plan)
    }

    /// Returns the latest decision on a plan.
    pub fn plan_decision(&self, plan: PlanId) -> Option<&PlanDecisionRecord> {
        self.plans.decisions.get(&plan)
    }

    /// Where `plan` stands on the active branch; `None` when it is not on it.
    ///
    /// `starting` says that an item that carries it out waits or runs.
    pub(crate) fn standing(&self, plan: PlanId, starting: bool) -> Option<PlanStanding> {
        let leaf = self.active_leaf()?;
        let head = self.plan(plan)?;
        let newest = self.newest_plan(leaf)?;
        if !self.is_ancestor(head.turn_id, leaf) {
            return None;
        }
        Some(if newest.plan_id != plan {
            PlanStanding::Superseded { by: newest.plan_id }
        } else if starting || self.carries_plan(leaf, plan) {
            PlanStanding::Accepted
        } else if self
            .plan_decision(plan)
            .is_some_and(|record| record.decision == PlanDecision::Rejected)
        {
            PlanStanding::Rejected
        } else {
            PlanStanding::Proposed
        })
    }

    /// The plan a new one proposed in `turn` replaces: the newest on its branch, unless
    /// that one was already carried out there.
    pub(crate) fn revised_plan(&self, turn: TurnId) -> Option<PlanId> {
        self.newest_plan(turn)
            .map(|head| head.plan_id)
            .filter(|plan| !self.carries_plan(turn, *plan))
    }

    /// Whether `turn` or a turn before it carried out `plan`.
    pub(crate) fn carries_plan(&self, turn: TurnId, plan: PlanId) -> bool {
        self.ancestry(turn).any(|turn| turn.plan_id == Some(plan))
    }

    /// The accepted plan the work after `turn` still follows, when `covered` or a turn before
    /// it carried it out. A newer plan, or a turn that does not work, ends it.
    pub(crate) fn carried_plan(&self, turn: TurnId, covered: TurnId) -> Option<PlanId> {
        let worker = self
            .ancestry(turn)
            .take_while(|turn| turn.mode == Mode::Agent)
            .find(|turn| turn.plan_id.is_some())?;
        worker
            .plan_id
            .filter(|_| self.is_ancestor(worker.turn_id, covered))
    }

    /// The start a user accepted for `plan` when `leaf` was the active leaf.
    pub(crate) fn accepted_start(&self, plan: PlanId, leaf: TurnId) -> Option<PlanStart> {
        let record = self.plan_decision(plan)?;
        match record.decision {
            PlanDecision::Accepted { start, .. } if record.leaf == leaf => Some(start),
            _ => None,
        }
    }

    pub(crate) fn newest_plan(&self, leaf: TurnId) -> Option<&PlanHead> {
        if self.plans.heads.is_empty() {
            return None;
        }
        let path: BTreeSet<TurnId> = self.ancestry(leaf).map(|turn| turn.turn_id).collect();
        self.plans
            .heads
            .values()
            .filter(|head| path.contains(&head.turn_id))
            .max_by_key(|head| head.proposed_seq)
    }

    pub(crate) fn insert_plan(&mut self, head: PlanHead) {
        Arc::make_mut(&mut self.plans.heads).insert(head.plan_id, head);
    }

    pub(crate) fn insert_decision(&mut self, record: PlanDecisionRecord) {
        Arc::make_mut(&mut self.plans.decisions).insert(record.plan_id, record);
    }

    /// Checks what stored plans must satisfy: every link names something stored.
    pub(super) fn check_plans(&self) -> Result<(), Error> {
        let corrupt = |detail| {
            session_err!(
                Corrupt {
                    entity: SessionEntity::Plan,
                    detail
                },
                "stored plans are inconsistent"
            )
        };
        for head in self.plans.heads.values() {
            if self.turn(head.turn_id).is_none() {
                return Err(corrupt("turn"));
            }
            let older = |plan| {
                self.plan(plan)
                    .is_some_and(|older| older.proposed_seq < head.proposed_seq)
            };
            if head.revises.is_some_and(|plan| !older(plan)) {
                return Err(corrupt("revises"));
            }
        }
        for record in self.plans.decisions.values() {
            if self.plan(record.plan_id).is_none() || self.turn(record.leaf).is_none() {
                return Err(corrupt("decision"));
            }
        }
        let unknown =
            |turn: &crate::TurnRecord| turn.plan_id.is_some_and(|plan| self.plan(plan).is_none());
        if self.turns().any(unknown) {
            return Err(corrupt("turn_plan"));
        }
        Ok(())
    }
}
