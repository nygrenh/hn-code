//! Crash recovery classification (S3-1 §2.7). Nothing here re-runs anything.
use crate::prelude::*;

use id_base::{AttemptId, ItemId, ToolCallId};

use crate::{Effects, InterruptReason, QueueChangeKind};

text_enum!(
    /// Whether an attempt's effect has a recorded end.
    AttemptState, "attempt_state" {
        /// Announced before the effect, with no recorded end.
        Started = "started",
        /// Ended.
        Finished = "finished",
    }
);

/// What an execution attempt does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttemptAction {
    /// A tool call.
    Tool(ToolCallId),
    /// A workspace-lane action.
    WorkspaceAction,
}

/// One `execution_attempts` row. A passive record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExecutionAttempt {
    /// The attempt.
    pub id: AttemptId,
    /// The owning item.
    pub item: ItemId,
    /// What it does.
    pub action: AttemptAction,
    /// Its state.
    pub state: AttemptState,
}

/// Whether a recovered item may ever be enqueued again without a user retry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Requeue {
    /// Only an explicit user retry can run it again.
    Never,
    /// Policy may re-enqueue it: its only effect is its own event.
    ByPolicy,
}

/// The classification of one interrupted item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interruption {
    /// Whether effects may have happened.
    pub effects: Effects,
    /// Whether it may be re-enqueued.
    pub requeue: Requeue,
}

/// One item changed by a recovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveredItem {
    /// The item.
    pub item: ItemId,
    /// Its classification.
    pub interruption: Interruption,
}

/// A planned recovery transaction's queue part.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryPlan {
    items: Vec<RecoveredItem>,
    attempts_to_close: Vec<AttemptId>,
    mutations: Vec<QueueMutation>,
}

impl RecoveryPlan {
    /// Returns the interrupted items.
    pub fn items(&self) -> &[RecoveredItem] {
        &self.items
    }

    /// Returns the attempts left `started`, to close in the same transaction.
    pub fn attempts_to_close(&self) -> &[AttemptId] {
        &self.attempts_to_close
    }

    /// Returns the row changes to commit.
    pub fn mutations(&self) -> &[QueueMutation] {
        &self.mutations
    }

    /// Returns the changes to apply after the commit.
    pub fn into_mutations(self) -> Vec<QueueMutation> {
        self.mutations
    }
}

/// Classifies an executing item found on actor open or at shutdown.
///
/// Effects are `Possible` iff one of the item's attempts is still `Started`.
///
/// # Errors
///
/// Returns [`ErrorKind::NotRecoverable`] unless `item` is Running or Stopping.
pub fn classify_interruption(
    item: &WorkItem,
    attempts: &[ExecutionAttempt],
) -> Result<Interruption, Error> {
    if !item.state().is_executing() {
        let state = item.state().kind();
        return Err(work_queue_err!(
            NotRecoverable {
                item: item.id(),
                state
            },
            format!("a {state} item is not interrupted")
        ));
    }
    let started = attempts
        .iter()
        .any(|attempt| attempt.item == item.id() && attempt.state == AttemptState::Started);
    Ok(Interruption {
        effects: if started {
            Effects::Possible
        } else {
            Effects::None
        },
        requeue: if item.kind() == ItemKind::GenerateTitle {
            Requeue::ByPolicy
        } else {
            Requeue::Never
        },
    })
}

impl WorkQueue {
    /// Plans recovery: executing items become Interrupted, queued items stay,
    /// and undelivered steer items revert to normal turns in place.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] if a revision is exhausted.
    pub fn plan_recovery(
        &self,
        attempts: &[ExecutionAttempt],
        reason: InterruptReason,
        by: Attribution,
    ) -> Result<RecoveryPlan, Error> {
        self.plan_recovery_with_turn_effects(attempts, reason, by, None)
    }

    /// Plans recovery with the session's derived effect evidence for its running turn.
    ///
    /// # Errors
    /// Returns the same errors as `plan_recovery`.
    pub fn plan_recovery_with_turn_effects(
        &self,
        attempts: &[ExecutionAttempt],
        reason: InterruptReason,
        by: Attribution,
        turn_effects: Option<(ItemId, Effects)>,
    ) -> Result<RecoveryPlan, Error> {
        let mut items = Vec::new();
        let mut mutations = Vec::new();
        for item in self.items().filter(|item| item.state().is_executing()) {
            let mut interruption = classify_interruption(item, attempts)?;
            if let Some((id, effects)) = turn_effects.filter(|(id, _)| *id == item.id()) {
                let _ = id;
                interruption.effects = effects;
            }
            let interrupted = item.transitioned(
                &Transition::Interrupt {
                    effects: interruption.effects,
                    reason,
                },
                by.at,
            )?;
            mutations.push(QueueMutation::new(
                interrupted.clone(),
                QueueChangeKind::Finished,
                by,
            ));
            mutations.extend(self.steer_reverts(&interrupted, by)?);
            items.push(RecoveredItem {
                item: item.id(),
                interruption,
            });
        }
        let attempts_to_close = attempts
            .iter()
            .filter(|attempt| attempt.state == AttemptState::Started)
            .map(|attempt| attempt.id)
            .collect();
        Ok(RecoveryPlan {
            items,
            attempts_to_close,
            mutations,
        })
    }
}
