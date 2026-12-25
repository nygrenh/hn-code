//! The optimistic overlay: authoritative rows with this client's unconfirmed
//! changes applied in intent order. A pure function of the feed projection and
//! the outbox, so it converges once the outbox drains.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::BTreeMap;

use id_base::ItemId;

use super::QueueModel;
use crate::outbox::OutboxEntry;
use crate::view::{
    ItemKind, ItemState, LaneKind, Mutation, OutboxState, ProvisionalItem, QueueEntry,
    QueueItemRow, QueueLane, QueueMove, QueueView, WorkItemView,
};
use crate::wire::intent_out::utf8_prefix;

/// Bytes of a work-item preview, as the master trims it.
const ITEM_PREVIEW: usize = 512;
/// Lane key of title generation.
const TITLE_LANE: &str = "title";

type LaneKey = (u16, Option<String>);

#[derive(Default)]
struct LaneRows {
    active: Vec<QueueItemRow>,
    provisional: Vec<ProvisionalItem>,
    terminal: Vec<QueueItemRow>,
}

fn lane_key(item: &WorkItemView) -> LaneKey {
    (item.lane.code(), item.lane_key.clone())
}

/// The lane a new item of `mutation` lands in.
fn new_item_lane(mutation: &Mutation) -> Option<LaneKey> {
    let (kind, key) = match mutation {
        Mutation::SendTurn { .. }
        | Mutation::Regenerate { .. }
        | Mutation::EditAndResend { .. }
        | Mutation::SetActiveBranch { .. }
        | Mutation::Summarise { .. }
        | Mutation::SelectContextRoot { .. }
        | Mutation::SetPolicy { .. } => (LaneKind::Turn, None),
        Mutation::GenerateTitle { .. } => (LaneKind::Background, Some(String::from(TITLE_LANE))),
        Mutation::Execute { .. } => (LaneKind::Workspace, None),
        Mutation::Stop { .. } => (LaneKind::Control, None),
        Mutation::RegisterProject { .. }
        | Mutation::UpdateProject { .. }
        | Mutation::ArchiveProject { .. }
        | Mutation::UnarchiveProject { .. }
        | Mutation::CreateSession { .. }
        | Mutation::RenameSession { .. }
        | Mutation::ArchiveSession { .. }
        | Mutation::UnarchiveSession { .. }
        | Mutation::DeleteSession { .. }
        | Mutation::Retry { .. }
        | Mutation::MoveQueueItem { .. }
        | Mutation::ReplaceQueueItem { .. }
        | Mutation::SetQueueItemOptions { .. }
        | Mutation::CancelQueueItem { .. }
        | Mutation::AddProfile { .. }
        | Mutation::UpdateProfile { .. }
        | Mutation::SetProfileSecret { .. }
        | Mutation::RespondApproval { .. }
        | Mutation::RespondPlan { .. }
        | Mutation::RespondSummaryChoice { .. }
        | Mutation::CreateInvite { .. }
        | Mutation::RevokeInvite { .. }
        | Mutation::RenameDevice { .. }
        | Mutation::RevokeDevice { .. } => return None,
    };
    Some((kind.code(), key))
}

fn provisional_preview(mutation: &Mutation) -> String {
    let text = match mutation {
        Mutation::SendTurn { markdown, .. } | Mutation::EditAndResend { markdown, .. } => {
            markdown.as_str()
        }
        Mutation::Summarise { focus, .. } => focus.as_deref().unwrap_or_default(),
        Mutation::Execute { argv, .. } => return utf8_prefix(&argv.join(" "), ITEM_PREVIEW),
        Mutation::RegisterProject { .. }
        | Mutation::UpdateProject { .. }
        | Mutation::ArchiveProject { .. }
        | Mutation::UnarchiveProject { .. }
        | Mutation::CreateSession { .. }
        | Mutation::RenameSession { .. }
        | Mutation::ArchiveSession { .. }
        | Mutation::UnarchiveSession { .. }
        | Mutation::DeleteSession { .. }
        | Mutation::Regenerate { .. }
        | Mutation::Retry { .. }
        | Mutation::SetActiveBranch { .. }
        | Mutation::SelectContextRoot { .. }
        | Mutation::SetPolicy { .. }
        | Mutation::GenerateTitle { .. }
        | Mutation::MoveQueueItem { .. }
        | Mutation::ReplaceQueueItem { .. }
        | Mutation::SetQueueItemOptions { .. }
        | Mutation::CancelQueueItem { .. }
        | Mutation::Stop { .. }
        | Mutation::AddProfile { .. }
        | Mutation::UpdateProfile { .. }
        | Mutation::SetProfileSecret { .. }
        | Mutation::RespondApproval { .. }
        | Mutation::RespondPlan { .. }
        | Mutation::RespondSummaryChoice { .. }
        | Mutation::CreateInvite { .. }
        | Mutation::RevokeInvite { .. }
        | Mutation::RenameDevice { .. }
        | Mutation::RevokeDevice { .. } => "",
    };
    utf8_prefix(text, ITEM_PREVIEW)
}

impl LaneRows {
    fn find(&mut self, item: ItemId) -> Option<&mut QueueItemRow> {
        self.active
            .iter_mut()
            .chain(self.terminal.iter_mut())
            .find(|row| *row.item.id.id() == item)
    }

    /// Moves a queued row; an anchor outside the lane leaves it where it is.
    fn relocate(&mut self, item: ItemId, to: QueueMove) -> bool {
        let Some(from) = self
            .active
            .iter()
            .position(|row| *row.item.id.id() == item && row.item.state == ItemState::Queued)
        else {
            return false;
        };
        let anchor = |rows: &[QueueItemRow], anchor: ItemId| {
            rows.iter().position(|row| *row.item.id.id() == anchor)
        };
        let rest_has = |anchor_id: ItemId| {
            anchor_id != item && self.active.iter().any(|row| *row.item.id.id() == anchor_id)
        };
        if let QueueMove::Before(target) | QueueMove::After(target) = to
            && !rest_has(target)
        {
            return false;
        }
        let row = self.active.remove(from);
        // Running rows stay ahead of queued ones.
        let head = self
            .active
            .iter()
            .position(|row| row.item.state == ItemState::Queued)
            .unwrap_or(self.active.len());
        let at = match to {
            QueueMove::Head => head,
            QueueMove::Tail => self.active.len(),
            QueueMove::Before(target) => anchor(&self.active, target).unwrap_or(head),
            QueueMove::After(target) => anchor(&self.active, target)
                .map_or(self.active.len(), |index| index.saturating_add(1)),
        };
        self.active.insert(at.max(head).min(self.active.len()), row);
        true
    }
}

/// Applies one unconfirmed queue edit to its row; `false` for anything else
/// or when the row is unknown.
fn apply_edit(lanes: &mut BTreeMap<LaneKey, LaneRows>, entry: &OutboxEntry) -> bool {
    let edit = matches!(
        entry.mutation,
        Mutation::MoveQueueItem { .. }
            | Mutation::ReplaceQueueItem { .. }
            | Mutation::SetQueueItemOptions { .. }
            | Mutation::CancelQueueItem { .. }
    );
    let Some(item) = entry.mutation.target_item().filter(|_| edit) else {
        return false;
    };
    let Some(lane) = lanes.values_mut().find(|lane| {
        lane.active
            .iter()
            .chain(&lane.terminal)
            .any(|row| *row.item.id.id() == item)
    }) else {
        return false;
    };
    if entry.state() == OutboxState::Conflict {
        if let Some(row) = lane.find(item) {
            row.conflicts.push(entry.intent);
        }
        return true;
    }
    if let Mutation::MoveQueueItem { to, .. } = entry.mutation {
        lane.relocate(item, to);
    }
    let Some(row) = lane.find(item) else {
        return true;
    };
    match &entry.mutation {
        Mutation::ReplaceQueueItem { markdown, .. } => {
            row.item.preview = utf8_prefix(markdown, ITEM_PREVIEW);
        }
        Mutation::SetQueueItemOptions {
            delivery,
            overrides,
            ..
        } => {
            if delivery.is_some() {
                row.item.delivery = *delivery;
            }
            if overrides.is_some() {
                row.item.overrides = *overrides;
            }
        }
        Mutation::CancelQueueItem { .. } => {
            if row.item.state == ItemState::Queued {
                row.item.state = ItemState::Cancelled;
            }
        }
        Mutation::RegisterProject { .. }
        | Mutation::UpdateProject { .. }
        | Mutation::ArchiveProject { .. }
        | Mutation::UnarchiveProject { .. }
        | Mutation::CreateSession { .. }
        | Mutation::RenameSession { .. }
        | Mutation::ArchiveSession { .. }
        | Mutation::UnarchiveSession { .. }
        | Mutation::DeleteSession { .. }
        | Mutation::SendTurn { .. }
        | Mutation::Regenerate { .. }
        | Mutation::EditAndResend { .. }
        | Mutation::Retry { .. }
        | Mutation::SetActiveBranch { .. }
        | Mutation::Summarise { .. }
        | Mutation::SelectContextRoot { .. }
        | Mutation::SetPolicy { .. }
        | Mutation::GenerateTitle { .. }
        | Mutation::MoveQueueItem { .. }
        | Mutation::Stop { .. }
        | Mutation::AddProfile { .. }
        | Mutation::UpdateProfile { .. }
        | Mutation::SetProfileSecret { .. }
        | Mutation::RespondApproval { .. }
        | Mutation::RespondPlan { .. }
        | Mutation::RespondSummaryChoice { .. }
        | Mutation::Execute { .. }
        | Mutation::CreateInvite { .. }
        | Mutation::RevokeInvite { .. }
        | Mutation::RenameDevice { .. }
        | Mutation::RevokeDevice { .. } => {}
    }
    row.pending.push(entry.intent);
    true
}

/// A provisional row for a change that creates an item.
fn add_provisional(lanes: &mut BTreeMap<LaneKey, LaneRows>, entry: &OutboxEntry) {
    let mutation = &entry.mutation;
    let (lane, kind, retry_of) = if let Mutation::Retry { item, .. } = mutation {
        let original = lanes.iter().find_map(|(key, lane)| {
            lane.active
                .iter()
                .chain(&lane.terminal)
                .find(|row| *row.item.id.id() == *item)
                .map(|row| (key.clone(), row.item.kind))
        });
        let (lane, kind) = original
            .map_or(((LaneKind::Turn.code(), None), None), |(lane, kind)| {
                (lane, Some(kind))
            });
        (lane, kind, Some(*item))
    } else {
        let Some(lane) = new_item_lane(mutation) else {
            return;
        };
        (lane, mutation.item_kind(), None)
    };
    let (delivery, overrides) = match &entry.mutation {
        Mutation::SendTurn {
            delivery,
            overrides,
            ..
        } => (Some(*delivery), Some(*overrides)),
        Mutation::Regenerate { overrides, .. } | Mutation::EditAndResend { overrides, .. } => {
            (None, Some(*overrides))
        }
        Mutation::Retry { overrides, .. } => (None, *overrides),
        Mutation::RegisterProject { .. }
        | Mutation::UpdateProject { .. }
        | Mutation::ArchiveProject { .. }
        | Mutation::UnarchiveProject { .. }
        | Mutation::CreateSession { .. }
        | Mutation::RenameSession { .. }
        | Mutation::ArchiveSession { .. }
        | Mutation::UnarchiveSession { .. }
        | Mutation::DeleteSession { .. }
        | Mutation::SetActiveBranch { .. }
        | Mutation::Summarise { .. }
        | Mutation::SelectContextRoot { .. }
        | Mutation::SetPolicy { .. }
        | Mutation::GenerateTitle { .. }
        | Mutation::MoveQueueItem { .. }
        | Mutation::ReplaceQueueItem { .. }
        | Mutation::SetQueueItemOptions { .. }
        | Mutation::CancelQueueItem { .. }
        | Mutation::Stop { .. }
        | Mutation::AddProfile { .. }
        | Mutation::UpdateProfile { .. }
        | Mutation::SetProfileSecret { .. }
        | Mutation::RespondApproval { .. }
        | Mutation::RespondPlan { .. }
        | Mutation::RespondSummaryChoice { .. }
        | Mutation::Execute { .. }
        | Mutation::CreateInvite { .. }
        | Mutation::RevokeInvite { .. }
        | Mutation::RenameDevice { .. }
        | Mutation::RevokeDevice { .. } => (None, None),
    };
    lanes
        .entry(lane)
        .or_default()
        .provisional
        .push(ProvisionalItem {
            intent: entry.intent,
            kind,
            preview: provisional_preview(&entry.mutation),
            delivery,
            overrides,
            retry_of,
            state: entry.state(),
            persistence: entry.persistence(),
        });
}

/// The queue as shown: feed rows, edits applied in intent order, new items
/// at their lane's tail.
pub(crate) fn queue_view<'a>(
    model: &QueueModel,
    outbox: impl Iterator<Item = &'a OutboxEntry>,
) -> QueueView {
    let mut lanes: BTreeMap<LaneKey, LaneRows> = BTreeMap::new();
    for known in model.known() {
        let row = QueueItemRow {
            item: known.item.clone(),
            pending: Vec::new(),
            conflicts: Vec::new(),
        };
        let lane = lanes.entry(lane_key(&known.item)).or_default();
        if known.item.state.is_over() {
            lane.terminal.push(row);
        } else {
            lane.active.push(row);
        }
    }
    for lane in lanes.values_mut() {
        lane.active.sort_by(|left, right| {
            (
                left.item.position,
                left.item.submitted_at,
                *left.item.id.id(),
            )
                .cmp(&(
                    right.item.position,
                    right.item.submitted_at,
                    *right.item.id.id(),
                ))
        });
        lane.terminal
            .sort_by_key(|row| std::cmp::Reverse(row.item.updated_at));
    }
    for entry in outbox {
        if !apply_edit(&mut lanes, entry) && entry.state() != OutboxState::Conflict {
            add_provisional(&mut lanes, entry);
        }
    }
    let session = model.session();
    let lanes = lanes
        .into_iter()
        .filter(|(_, rows)| {
            !(rows.active.is_empty() && rows.provisional.is_empty() && rows.terminal.is_empty())
        })
        .map(|((kind, key), rows)| QueueLane {
            kind: LaneKind::from_code(kind),
            key,
            entries: rows
                .active
                .into_iter()
                .map(|row| QueueEntry::Item(Box::new(row)))
                .chain(rows.provisional.into_iter().map(QueueEntry::Provisional))
                .chain(
                    rows.terminal
                        .into_iter()
                        .map(|row| QueueEntry::Item(Box::new(row))),
                )
                .collect(),
        })
        .collect();
    QueueView {
        session,
        loaded: model.loaded(),
        sync: model.sync(),
        change_seq: model.cursor().unwrap_or(0),
        lanes,
    }
}
