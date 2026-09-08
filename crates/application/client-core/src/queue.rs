use crate::prelude::*;

use std::collections::BTreeMap;

/// Validated, in-memory projection of the master's operational command queue.
///
/// This cache is deliberately not persisted. A client sends `ResumeQueue` on
/// every new connection, so reconnect reconciliation remains authoritative.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct QueueCache {
    items: BTreeMap<id_base::Id, protocol::WireQueueItemSummary>,
    details: BTreeMap<id_base::Id, protocol::QueueItemDetailResponse>,
    cursor: u64,
    queue_revision: u64,
    has_more: bool,
}

impl QueueCache {
    pub const fn cursor(&self) -> u64 {
        self.cursor
    }
    pub const fn queue_revision(&self) -> u64 {
        self.queue_revision
    }
    pub const fn has_more(&self) -> bool {
        self.has_more
    }

    /// Returns summaries in the master's stable `(position, item_id)` order.
    pub fn items(&self) -> Vec<&protocol::WireQueueItemSummary> {
        let mut items: Vec<_> = self.items.values().collect();
        items.sort_by_key(|item| (item.position, item.item_id));
        items
    }

    pub(crate) fn replace_snapshot(
        &mut self,
        response: &protocol::QueueSnapshotResponse,
    ) -> Result<(), Error> {
        validate(protocol::Message::QueueSnapshot(response.clone()))?;
        self.items = response
            .items
            .iter()
            .cloned()
            .map(|item| (item.item_id, item))
            .collect();
        // QueueSnapshotResponse has no feed cursor. Treat the snapshot as a
        // new reconciliation epoch rather than retaining a cursor from the
        // discarded item map; the next resume safely starts at the feed head.
        self.cursor = 0;
        self.details.clear();
        self.queue_revision = response.queue_revision;
        self.has_more = response.has_more;
        Ok(())
    }

    pub fn detail(&self, item_id: id_base::Id) -> Option<&protocol::QueueItemDetailResponse> {
        self.details.get(&item_id)
    }

    pub(crate) fn apply_detail(
        &mut self,
        response: protocol::QueueItemDetailResponse,
    ) -> Result<(), Error> {
        validate(protocol::Message::QueueItemDetail(response.clone()))?;
        self.items
            .insert(response.item.item_id, response.item.clone());
        self.details.insert(response.item.item_id, response);
        Ok(())
    }

    pub(crate) fn apply_change(
        &mut self,
        sequence: u64,
        item: protocol::WireQueueItemSummary,
    ) -> Result<ApplyResult, Error> {
        validate(protocol::Message::QueueChanged(
            protocol::QueueChangedResponse {
                request_id: None,
                sequence,
                item: item.clone(),
            },
        ))?;
        if sequence <= self.cursor {
            return Ok(ApplyResult::Duplicate);
        }
        if self.cursor != 0 && sequence != self.cursor + 1 {
            return Ok(ApplyResult::ResyncRequired);
        }
        self.items.insert(item.item_id, item.clone());
        self.details.remove(&item.item_id);
        self.cursor = sequence;
        self.queue_revision = self.queue_revision.max(item.queue_revision);
        Ok(ApplyResult::Applied)
    }

    pub(crate) fn apply_sync(
        &mut self,
        response: &protocol::QueueSyncResponse,
    ) -> Result<usize, Error> {
        validate(protocol::Message::QueueSync(response.clone()))?;
        if response.snapshot_required {
            self.items.clear();
            self.cursor = 0;
            self.queue_revision = 0;
            self.has_more = false;
            return Ok(0);
        }
        let mut preview = self.clone();
        let mut applied = 0;
        for change in &response.changes {
            match preview.apply_change(change.sequence, change.item.clone())? {
                ApplyResult::Applied => applied += 1,
                ApplyResult::Duplicate => {}
                ApplyResult::ResyncRequired => {
                    return Err(crate::protocol_error(
                        "queue sync requires snapshot reconciliation",
                    ));
                }
            }
        }
        if preview.cursor != response.cursor {
            return Err(crate::protocol_error(
                "queue sync cursor does not match its changes",
            ));
        }
        preview.has_more = response.has_more;
        *self = preview;
        Ok(applied)
    }
}

fn validate(message: protocol::Message) -> Result<(), Error> {
    protocol::Frame::new(message)
        .validate()
        .map_err(|error| crate::protocol_error_with_source("queue response is invalid", error))
}
