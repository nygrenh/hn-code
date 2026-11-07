//! Stop's effect on item state (S3-1 §2.5).
use crate::prelude::*;

use id_base::ItemId;

use crate::{ControlPayload, EndedBy, StopScope};

use super::{QueueChangeKind, control_row};

/// One item a Stop reached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StopTarget {
    /// The item.
    pub item: ItemId,
    /// Its state before the Stop.
    pub prior: StateKind,
    /// Its state after the Stop; unchanged for a no-op.
    pub result: StateKind,
}

/// A planned Stop: the control row, the targets, and every row change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StopPlan {
    targets: Vec<StopTarget>,
    mutations: Vec<QueueMutation>,
}

impl StopPlan {
    /// Returns the targets, for `stop_targets` and the reply.
    pub fn targets(&self) -> &[StopTarget] {
        &self.targets
    }

    /// Returns the changes to commit: the control row first, then the targets.
    pub fn mutations(&self) -> &[QueueMutation] {
        &self.mutations
    }

    /// Returns the changes to apply after the commit.
    pub fn into_mutations(self) -> Vec<QueueMutation> {
        self.mutations
    }
}

impl WorkQueue {
    /// Plans a Stop. Queued targets become Cancelled, Running targets become
    /// Stopping, and items outside the scope stay queued (D2.3).
    ///
    /// `RunningTurn` with nothing running plans an empty target list.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ItemNotFound`] for `Item` naming no non-terminal
    /// item. The caller then loads the row: a terminal row goes to
    /// [`WorkQueue::plan_stop_terminal`], and a missing one is not found.
    pub fn plan_stop(
        &self,
        stop_id: ItemId,
        scope: StopScope,
        by: Attribution,
    ) -> Result<StopPlan, Error> {
        let mut mutations = vec![stop_row(stop_id, scope, by)?];
        let mut targets = Vec::new();
        for item in self.stop_scope_items(scope)? {
            let prior = item.state().kind();
            match stop_mutation(item, stop_id, by)? {
                Some(mutation) => {
                    targets.push(StopTarget {
                        item: item.id(),
                        prior,
                        result: mutation.item().state().kind(),
                    });
                    mutations.push(mutation);
                }
                None => targets.push(StopTarget {
                    item: item.id(),
                    prior,
                    result: prior,
                }),
            }
        }
        Ok(StopPlan { targets, mutations })
    }

    /// Plans a Stop whose target is already terminal: a no-op that reports its state.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidItem`] when `target` is not terminal.
    pub fn plan_stop_terminal(
        &self,
        stop_id: ItemId,
        target: &WorkItem,
        by: Attribution,
    ) -> Result<StopPlan, Error> {
        if !target.state().is_terminal() {
            return Err(work_queue_err!(
                InvalidItem { field: "state" },
                "stop target is not terminal"
            ));
        }
        let state = target.state().kind();
        Ok(StopPlan {
            targets: vec![StopTarget {
                item: target.id(),
                prior: state,
                result: state,
            }],
            mutations: vec![stop_row(stop_id, StopScope::Item(target.id()), by)?],
        })
    }

    fn stop_scope_items(&self, scope: StopScope) -> Result<Vec<&WorkItem>, Error> {
        match scope {
            StopScope::RunningTurn => Ok(self
                .lane_items(&Lane::Turn)
                .into_iter()
                .filter(|item| item.state().is_executing())
                .collect()),
            StopScope::Item(id) => Ok(vec![self.live(id)?]),
            StopScope::Everything => {
                let mut items: Vec<_> = self.items.values().collect();
                items.sort_by(|left, right| {
                    (left.lane(), left.position()).cmp(&(right.lane(), right.position()))
                });
                Ok(items)
            }
        }
    }
}

fn stop_row(stop_id: ItemId, scope: StopScope, by: Attribution) -> Result<QueueMutation, Error> {
    control_row(
        stop_id,
        ItemPayload::Control(ControlPayload::Stop(scope)),
        by,
    )
}

/// Returns the target's change; an item already Stopping is a no-op.
fn stop_mutation(
    item: &WorkItem,
    stop_id: ItemId,
    by: Attribution,
) -> Result<Option<QueueMutation>, Error> {
    let (transition, change) = match item.state() {
        ItemState::Queued => (
            Transition::Cancel {
                by: EndedBy {
                    actor: by.by,
                    stop_item: Some(stop_id),
                },
            },
            QueueChangeKind::Cancelled,
        ),
        ItemState::Running => (Transition::RequestStop, QueueChangeKind::StopRequested),
        _ => return Ok(None),
    };
    let changed = item.transitioned(&transition, by.at)?;
    Ok(Some(QueueMutation::new(changed, change, by)))
}
