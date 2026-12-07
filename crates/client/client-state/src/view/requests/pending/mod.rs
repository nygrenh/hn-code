//! Pending actions grouped by the entities they affect.
use crate::prelude::*;

use std::collections::{BTreeMap, VecDeque};

use super::Target;
use crate::view::{IntentFailure, IntentId, IntentStatus, Mutation, MutationKind, RpcFailure};

/// Maximum number of pending action views retained by one client.
pub const MAX_PENDING: usize = 256;

/// How an action is waiting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PendingState {
    /// Awaiting an outcome from a request sent once.
    InFlight,
    /// Queued for delivery, possibly offline.
    Queued,
    /// Delivery was interrupted; the outcome is not known.
    Uncertain,
    /// A concurrent change needs resolution before retrying.
    Conflict(RpcFailure),
}

/// An outstanding action on a target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingView {
    /// The action's id, for conflict resolution.
    pub intent: IntentId,
    /// The specific change.
    pub kind: MutationKind,
    /// Current wait state.
    pub state: PendingState,
}

/// Identifies the action a mutation's status concerns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntentAction {
    /// The entity or collection that changed.
    pub target: Target,
    /// The specific change.
    pub kind: MutationKind,
}

/// Most recent terminal result for a target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActionOutcome {
    /// Which action finished.
    pub intent: IntentId,
    /// The specific change.
    pub kind: MutationKind,
    /// Whether the action succeeded, or why it failed.
    pub result: Result<(), IntentFailure>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Pending {
    by_target: BTreeMap<Target, VecDeque<PendingView>>,
    by_intent: BTreeMap<IntentId, Target>,
    order: VecDeque<IntentId>,
    outcomes: BTreeMap<Target, ActionOutcome>,
    outcome_order: VecDeque<Target>,
}

impl Pending {
    pub(super) fn get(&self, target: Target) -> Option<&PendingView> {
        self.by_target.get(&target)?.back()
    }

    pub(super) fn action(&self, id: IntentId) -> Option<IntentAction> {
        let target = *self.by_intent.get(&id)?;
        let action = self
            .by_target
            .get(&target)?
            .iter()
            .find(|action| action.intent == id)?;
        Some(IntentAction {
            target,
            kind: action.kind,
        })
    }

    pub(super) fn outcome(&self, target: Target) -> Option<&ActionOutcome> {
        self.outcomes.get(&target)
    }

    pub(super) fn begin(&mut self, id: IntentId, mutation: &Mutation) {
        self.remove(id);
        let target = Target::of(mutation);
        self.outcomes.remove(&target);
        self.outcome_order.retain(|entry| *entry != target);
        self.by_target
            .entry(target)
            .or_default()
            .push_back(PendingView {
                intent: id,
                kind: mutation.kind(),
                state: PendingState::InFlight,
            });
        self.by_intent.insert(id, target);
        self.order.push_back(id);
        // Eviction forgets the oldest view; it never changes outbox delivery.
        if self.order.len() > MAX_PENDING
            && let Some(oldest) = self.order.front().copied()
        {
            self.remove(oldest);
        }
    }

    pub(super) fn apply(&mut self, id: IntentId, status: &IntentStatus) {
        let state = match status {
            IntentStatus::Queued => PendingState::Queued,
            IntentStatus::Uncertain => PendingState::Uncertain,
            IntentStatus::Conflict(failure) => PendingState::Conflict(failure.clone()),
            IntentStatus::Completed(_) => return self.finish(id, Ok(())),
            IntentStatus::Failed(failure) => return self.finish(id, Err(failure.clone())),
        };
        if let Some(target) = self.by_intent.get(&id)
            && let Some(actions) = self.by_target.get_mut(target)
            && let Some(action) = actions.iter_mut().find(|action| action.intent == id)
        {
            action.state = state;
        }
    }

    fn finish(&mut self, id: IntentId, result: Result<(), IntentFailure>) {
        let Some(target) = self.by_intent.get(&id).copied() else {
            return;
        };
        if !self.outcomes.contains_key(&target)
            && let Some(action) = self.get(target).filter(|action| action.intent == id)
        {
            self.outcomes.insert(
                target,
                ActionOutcome {
                    intent: id,
                    kind: action.kind,
                    result,
                },
            );
            self.outcome_order.push_back(target);
            if self.outcome_order.len() > MAX_PENDING
                && let Some(oldest) = self.outcome_order.pop_front()
            {
                self.outcomes.remove(&oldest);
            }
        }
        self.remove(id);
    }

    fn remove(&mut self, id: IntentId) {
        let Some(target) = self.by_intent.remove(&id) else {
            return;
        };
        if let Some(actions) = self.by_target.get_mut(&target) {
            actions.retain(|action| action.intent != id);
            if actions.is_empty() {
                self.by_target.remove(&target);
            }
        }
        self.order.retain(|entry| *entry != id);
    }
}
