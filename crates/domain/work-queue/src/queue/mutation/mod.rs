//! Planned row changes and their feed entries.
use crate::prelude::*;

text_enum!(
    /// The kinds of `queue_changes` rows.
    QueueChangeKind, "change" {
        /// Added to the queue.
        Enqueued = "enqueued",
        /// Moved or renumbered.
        Moved = "moved",
        /// Payload replaced.
        Replaced = "replaced",
        /// Overrides changed.
        OverridesSet = "overrides_set",
        /// Steer flag changed.
        SteerSet = "steer_set",
        /// Claimed.
        Claimed = "claimed",
        /// Stop requested.
        StopRequested = "stop_requested",
        /// Reached a terminal state, or a control record was born.
        Finished = "finished",
        /// Cancelled.
        Cancelled = "cancelled",
        /// Delivered to a running turn.
        Delivered = "delivered",
        /// An undelivered steer item became a normal turn in place.
        RevertedToTurn = "reverted_to_turn",
    }
);

/// One planned row change: the item's new value and the feed entry for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueMutation {
    item: WorkItem,
    change: QueueChangeKind,
    by: Attribution,
}

impl QueueMutation {
    pub(crate) fn new(item: WorkItem, change: QueueChangeKind, by: Attribution) -> Self {
        Self { item, change, by }
    }

    /// Returns the item after the change.
    pub fn item(&self) -> &WorkItem {
        &self.item
    }

    /// Returns the item after the change, consuming the mutation.
    pub fn into_item(self) -> WorkItem {
        self.item
    }

    /// Returns the feed entry kind.
    pub fn change(&self) -> QueueChangeKind {
        self.change
    }

    /// Returns who made the change and when.
    pub fn attribution(&self) -> Attribution {
        self.by
    }
}
