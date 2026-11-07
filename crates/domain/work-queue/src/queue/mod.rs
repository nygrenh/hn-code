//! The session's non-terminal items and the planning of changes to them.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use id_base::{ItemId, ProjectId};

use crate::{LanePosition, TurnOverrides, WorkItemParts};

pub use lifecycle::FinishOutcome;
pub use limits::{QueueLimitKind, QueueLimits};
pub use mutation::{QueueChangeKind, QueueMutation};
pub(crate) use position::Placement;
pub use stop::{StopPlan, StopTarget};

mod edit;
mod enqueue;
mod lifecycle;
mod limits;
mod mutation;
mod position;
mod stop;

/// What a queue needs to know about its session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueConfig {
    /// The session's project, for `repo` admission.
    pub project: ProjectId,
    /// The bounds.
    pub limits: QueueLimits,
}

/// The session's non-terminal items.
///
/// Terminal rows stay in the store: [`WorkQueue::apply`] drops an item when it
/// reaches a terminal state, so memory is bounded by the queue limits.
/// Every planning method takes `&self`; the state changes only in `apply`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkQueue {
    config: QueueConfig,
    items: BTreeMap<ItemId, WorkItem>,
}

impl WorkQueue {
    /// Rebuilds a queue from the store's non-terminal rows.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::DuplicateItem`] for a repeated id, and
    /// [`ErrorKind::InvalidItem`] for a terminal row, a repeated position in a
    /// lane, or two executing items in a lane.
    pub fn restore(config: QueueConfig, items: Vec<WorkItem>) -> Result<Self, Error> {
        let mut by_id = BTreeMap::new();
        let mut positions = BTreeSet::new();
        let mut executing = BTreeSet::new();
        for item in items {
            let id = item.id();
            if item.state().is_terminal() {
                return Err(invalid_row(
                    "state",
                    "a restored queue holds no terminal item",
                ));
            }
            if !positions.insert((item.lane().clone(), item.position())) {
                return Err(invalid_row("position", "two items share a lane position"));
            }
            if item.state().is_executing() && !executing.insert(item.lane().clone()) {
                return Err(invalid_row("state", "two items execute in one lane"));
            }
            if by_id.insert(id, item).is_some() {
                return Err(work_queue_err!(
                    DuplicateItem { item: id },
                    "repeated item id"
                ));
            }
        }
        Ok(Self {
            config,
            items: by_id,
        })
    }

    /// Returns the configuration.
    pub fn config(&self) -> &QueueConfig {
        &self.config
    }

    /// Returns one non-terminal item.
    pub fn item(&self, id: ItemId) -> Option<&WorkItem> {
        self.items.get(&id)
    }

    /// Returns every non-terminal item, by id.
    pub fn items(&self) -> impl Iterator<Item = &WorkItem> {
        self.items.values()
    }

    /// Returns a lane's non-terminal items in position order.
    pub fn lane_items(&self, lane: &Lane) -> Vec<&WorkItem> {
        let mut items: Vec<_> = self
            .items
            .values()
            .filter(|item| item.lane() == lane)
            .collect();
        items.sort_by_key(|item| item.position());
        items
    }

    /// Applies committed mutations in order. Call it only after the commit succeeds.
    pub fn apply(&mut self, mutations: impl IntoIterator<Item = QueueMutation>) {
        for mutation in mutations {
            let item = mutation.into_item();
            if item.state().is_terminal() {
                self.items.remove(&item.id());
            } else {
                self.items.insert(item.id(), item);
            }
        }
    }

    /// Returns `true` while a turn-lane item occupies the lane.
    pub(crate) fn turn_is_running(&self) -> bool {
        self.items
            .values()
            .any(|item| item.lane() == &Lane::Turn && item.state().is_executing())
    }

    fn queued_totals(&self) -> (u32, u64) {
        self.items
            .values()
            .filter(|item| item.state() == &ItemState::Queued)
            .fold((0, 0), |(count, bytes), item| {
                (count + 1, bytes + item.payload().payload_bytes())
            })
    }

    /// Checks the bounds for `added_items` more items holding `added_bytes` more bytes.
    pub(crate) fn check_limits(&self, added_items: u32, added_bytes: u64) -> Result<(), Error> {
        let (count, bytes) = self.queued_totals();
        let limits = self.config.limits;
        if count.saturating_add(added_items) > limits.max_items {
            return Err(limit_error(QueueLimitKind::Items));
        }
        if bytes.saturating_add(added_bytes) > limits.max_bytes {
            return Err(limit_error(QueueLimitKind::Bytes));
        }
        Ok(())
    }
}

/// Builds a control record: born terminal, never queued.
pub(crate) fn control_row(
    id: ItemId,
    payload: ItemPayload,
    by: Attribution,
) -> Result<QueueMutation, Error> {
    let item = WorkItem::try_from(WorkItemParts {
        id,
        lane: Lane::Control,
        payload,
        state: ItemState::Succeeded,
        position: LanePosition::ZERO,
        delivery: Delivery::NextTurn,
        overrides: TurnOverrides::default(),
        retry_of: None,
        revision: ItemRevision::INITIAL,
        resources: ResourceSet::default(),
        submitted: by,
        edited: None,
        claimed_at: None,
        cancel_requested_at: None,
        finished_at: Some(by.at),
    })?;
    Ok(QueueMutation::new(item, QueueChangeKind::Finished, by))
}

pub(crate) fn invalid_row(field: &'static str, message: &'static str) -> Error {
    work_queue_err!(InvalidItem { field }, message)
}

fn limit_error(limit: QueueLimitKind) -> Error {
    work_queue_err!(QueueLimit { limit }, format!("{limit} limit reached"))
}
