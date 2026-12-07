//! One session's queue from its feed (S3-3 §3.3): snapshot pages, then
//! changes by `change_seq`; replies to this client's own changes may arrive
//! before or after the feed carries them.
use crate::prelude::*;

use std::collections::BTreeMap;

use id_base::{ItemId, MasterId, SessionId};
use protocol::{Page, QueueChange, QueueChanges, QueueSnapshotPage, WorkItemSummary};

use crate::view::{Fetch, IntentFailure, SyncState, WorkItemView};
use crate::wire::inbound::work_item;

pub(crate) use overlay::queue_view;

mod overlay;

/// Most items a buffered snapshot may hold.
const MAX_SNAPSHOT_ITEMS: usize = 65_536;

/// An item and the feed position that last set it.
#[derive(Clone, Debug)]
pub(crate) struct Known {
    pub(crate) seq: u64,
    pub(crate) item: WorkItemView,
}

#[derive(Debug)]
pub(crate) struct QueueModel {
    session: Q<SessionId>,
    include_terminal: u16,
    cursor: Option<u64>,
    items: BTreeMap<ItemId, Known>,
    pending: Option<Vec<WorkItemView>>,
    loaded: bool,
    fetch: Fetch,
    sync: SyncState,
}

impl QueueModel {
    pub(crate) const fn new(session: Q<SessionId>, include_terminal: u16) -> Self {
        Self {
            session,
            include_terminal,
            cursor: None,
            items: BTreeMap::new(),
            pending: None,
            loaded: false,
            fetch: Fetch::Idle,
            sync: SyncState::Detached,
        }
    }

    pub(crate) const fn cursor(&self) -> Option<u64> {
        self.cursor
    }

    pub(crate) const fn include_terminal(&self) -> u16 {
        self.include_terminal
    }

    pub(crate) fn set_sync(&mut self, sync: SyncState) {
        self.sync = sync;
    }

    pub(crate) const fn fetch(&self) -> &Fetch {
        &self.fetch
    }

    pub(crate) fn fetch_failed(&mut self, failure: IntentFailure) {
        self.fetch = Fetch::Failed(failure);
        self.pending = None;
        self.sync = SyncState::Detached;
    }

    /// A new subscription starts; a half-received snapshot is void.
    pub(crate) fn subscription_started(&mut self) {
        self.pending = None;
        self.sync = SyncState::CatchingUp;
        self.fetch = Fetch::InFlight;
    }

    /// The master asked for a full resync: the next subscribe asks for a snapshot.
    pub(crate) fn reset(&mut self) {
        self.cursor = None;
        self.pending = None;
    }

    pub(crate) fn item(&self, id: ItemId) -> Option<&WorkItemView> {
        self.items.get(&id).map(|known| &known.item)
    }

    /// Buffers a page; the last one replaces every item at once. A snapshot
    /// also answers a cursor below the master's floor (S3-3 §3.3).
    pub(crate) fn apply_snapshot(
        &mut self,
        master: MasterId,
        page: QueueSnapshotPage,
    ) -> Result<(), Error> {
        let mut buffer = self.pending.take().unwrap_or_default();
        for item in page.items {
            buffer.push(work_item(master, item)?);
        }
        if buffer.len() > MAX_SNAPSHOT_ITEMS {
            return Err(client_state_err!(
                Invalid { field: "snapshot" },
                "queue snapshot is too large"
            ));
        }
        match page.page {
            Page::More => self.pending = Some(buffer),
            Page::Last => {
                let seq = page.cursor.change_seq;
                self.items = buffer
                    .into_iter()
                    .map(|item| (*item.id.id(), Known { seq, item }))
                    .collect();
                self.cursor = Some(seq);
                self.loaded = true;
            }
        }
        Ok(())
    }

    /// Applies changes past the cursor in order. Stops at the first bad row,
    /// leaving the cursor on the last applied change.
    pub(crate) fn apply_changes(
        &mut self,
        master: MasterId,
        changes: QueueChanges,
    ) -> Result<(), Error> {
        for entry in changes.changes {
            if self.cursor.is_some_and(|cursor| entry.change_seq <= cursor) {
                continue;
            }
            match entry.change {
                QueueChange::Upsert(item) => {
                    self.upsert(work_item(master, item)?, entry.change_seq);
                }
                QueueChange::Removed(item) => {
                    self.items.remove(&item);
                }
            }
            self.cursor = Some(entry.change_seq);
        }
        Ok(())
    }

    /// The feed reached its head.
    pub(crate) fn live(&mut self) {
        self.finish_replay();
        self.sync = SyncState::Live;
    }

    /// The feed completed a replay without remaining live.
    pub(crate) fn finish_replay(&mut self) {
        self.loaded = true;
        self.fetch = Fetch::Idle;
    }

    /// A reply's item at its change position. Ignored when the feed already
    /// passed that position or the item holds a later change.
    pub(crate) fn note_reply(&mut self, master: MasterId, item: WorkItemSummary, seq: u64) {
        if self.cursor.is_some_and(|cursor| seq <= cursor) {
            return;
        }
        if let Ok(view) = work_item(master, item) {
            self.upsert(view, seq);
        }
    }

    fn upsert(&mut self, item: WorkItemView, seq: u64) {
        let id = *item.id.id();
        if self.items.get(&id).is_none_or(|known| known.seq < seq) {
            self.items.insert(id, Known { seq, item });
        }
    }

    pub(crate) fn known(&self) -> impl Iterator<Item = &Known> {
        self.items.values()
    }

    pub(crate) const fn session(&self) -> Q<SessionId> {
        self.session
    }

    pub(crate) const fn loaded(&self) -> bool {
        self.loaded
    }

    pub(crate) const fn sync(&self) -> SyncState {
        self.sync
    }
}
