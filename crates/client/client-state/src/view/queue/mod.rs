//! A session's queue: authoritative rows from the queue feed plus this client's
//! unconfirmed changes laid over them.
use crate::prelude::*;

use id_base::{ItemId, SessionId};

use super::catalog::WorkItemView;
use super::codes::{ItemKind, ItemState, LaneKind};
use super::intent::{Delivery, IntentId, OutboxPersistence, OutboxState, TurnOverrides};
use super::session::SyncState;

/// A change this client sent that has no item yet: shown at its lane's tail.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvisionalItem {
    /// The intent that will create the item.
    pub intent: IntentId,
    /// The item kind, when known before the master answers.
    pub kind: Option<ItemKind>,
    /// What it shows.
    pub preview: String,
    /// Delivery of a turn.
    pub delivery: Option<Delivery>,
    /// Overrides of a turn.
    pub overrides: Option<TurnOverrides>,
    /// The item it retries.
    pub retry_of: Option<ItemId>,
    /// Where the outbox has it.
    pub state: OutboxState,
    /// Whether it survives a restart; a memory-only change is lost on exit.
    pub persistence: OutboxPersistence,
}

/// An item the master reported, with this client's pending edits applied.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueItemRow {
    /// The item as shown: authoritative, then pending edits in intent order.
    pub item: WorkItemView,
    /// Unconfirmed edits already applied to `item`.
    pub pending: Vec<IntentId>,
    /// Edits held for a stale revision; not applied.
    pub conflicts: Vec<IntentId>,
}

impl QueueItemRow {
    /// Whether every shown value is confirmed by the master.
    pub fn is_settled(&self) -> bool {
        self.pending.is_empty() && self.conflicts.is_empty()
    }
}

/// One row of a lane.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueueEntry {
    /// A known item.
    Item(Box<QueueItemRow>),
    /// An item this client is still creating.
    Provisional(ProvisionalItem),
}

impl QueueEntry {
    /// The item, unless it is still provisional.
    pub const fn item(&self) -> Option<&WorkItemView> {
        match self {
            Self::Item(row) => Some(&row.item),
            Self::Provisional(_) => None,
        }
    }
}

/// One lane in execution order: non-terminal items by position, then
/// provisional rows, then terminal items most recent first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueLane {
    /// Lane kind.
    pub kind: LaneKind,
    /// Lane key, for keyed lanes such as `title`.
    pub key: Option<String>,
    /// Rows.
    pub entries: Vec<QueueEntry>,
}

impl QueueLane {
    /// Items still queued, in the order they will run.
    pub fn queued(&self) -> impl Iterator<Item = &WorkItemView> {
        self.entries
            .iter()
            .filter_map(QueueEntry::item)
            .filter(|item| item.state == ItemState::Queued)
    }
}

/// A snapshot of one followed queue.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueView {
    /// The session.
    pub session: Q<SessionId>,
    /// Whether the first snapshot has arrived.
    pub loaded: bool,
    /// Subscription state.
    pub sync: SyncState,
    /// Last applied queue feed position; 0 before the first snapshot.
    pub change_seq: u64,
    /// Lanes in kind order; only lanes with rows.
    pub lanes: Vec<QueueLane>,
}

impl QueueView {
    /// The lane of `kind` and `key`.
    pub fn lane(&self, kind: LaneKind, key: Option<&str>) -> Option<&QueueLane> {
        self.lanes
            .iter()
            .find(|lane| lane.kind == kind && lane.key.as_deref() == key)
    }

    /// The row of `item`, in any lane.
    pub fn row(&self, item: ItemId) -> Option<&QueueItemRow> {
        self.lanes
            .iter()
            .flat_map(|lane| &lane.entries)
            .find_map(|entry| match entry {
                QueueEntry::Item(row) if *row.item.id.id() == item => Some(row.as_ref()),
                QueueEntry::Item(_) | QueueEntry::Provisional(_) => None,
            })
    }

    /// Whether a queued message is to be taken by the running turn.
    pub fn steer_waits(&self) -> bool {
        self.items()
            .any(|item| item.delivery == Some(Delivery::Steer) && item.state == ItemState::Queued)
    }

    /// Every known item, lane by lane.
    pub fn items(&self) -> impl Iterator<Item = &WorkItemView> {
        self.lanes
            .iter()
            .flat_map(|lane| &lane.entries)
            .filter_map(QueueEntry::item)
    }
}
