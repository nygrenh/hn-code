//! What the queue pane shows, built from a [`QueueView`]: rows keyed by durable
//! ids and the actions each row allows. Pure.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::ItemId;
use client_state::view::{
    Delivery, FailureClass, IntentId, ItemKind, ItemState, LaneKind, OutboxState, Q, QueueEntry,
    QueueView,
};

/// A row key: stable while its item, or its provisional intent, exists.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum QueueKey {
    /// A known item.
    Item(Q<ItemId>),
    /// A change still creating its item.
    Provisional(IntentId),
}

/// What a row's state badge says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Shown {
    /// A known item's state.
    Item(ItemState),
    /// A provisional row's outbox state.
    Sending(OutboxState),
}

/// One row and what it allows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Row<'a> {
    pub(crate) key: QueueKey,
    /// The item; `None` while provisional.
    pub(crate) item: Option<Q<ItemId>>,
    /// Revision edits are made against.
    pub(crate) revision: u32,
    pub(crate) shown: Shown,
    /// Why the item failed.
    pub(crate) failure: Option<FailureClass>,
    pub(crate) kind: Option<ItemKind>,
    pub(crate) delivery: Option<Delivery>,
    pub(crate) preview: String,
    /// Whether every shown value is confirmed.
    pub(crate) settled: bool,
    /// Unconfirmed changes shown in the row.
    pub(crate) intents: &'a [IntentId],
    /// The queued neighbour an up move goes before.
    pub(crate) up: Option<ItemId>,
    /// The queued neighbour a down move goes after.
    pub(crate) down: Option<ItemId>,
    pub(crate) can_edit: bool,
    pub(crate) can_steer: bool,
    pub(crate) can_cancel: bool,
    pub(crate) can_retry: bool,
}

/// One lane's rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LaneRows<'a> {
    pub(crate) kind: LaneKind,
    pub(crate) key: Option<&'a str>,
    pub(crate) rows: Vec<Row<'a>>,
}

impl Row<'_> {
    /// Whether a change it shows is held in memory only (`unsaved`).
    pub(crate) fn unsaved(&self, unsaved: &HashSet<IntentId>) -> bool {
        self.intents.iter().any(|intent| unsaved.contains(intent))
    }
}

/// The rows of one phase, across lanes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Section<'a> {
    pub(crate) phase: client_present::QueuePhase,
    pub(crate) rows: Vec<Row<'a>>,
}

impl Section<'_> {
    /// The heading.
    pub(crate) fn title(&self) -> String {
        client_present::queue_phase(self.phase)
            .headline
            .into_owned()
    }
}

/// A held change waiting for rebase or discard.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Conflict<'a> {
    pub(crate) intent: IntentId,
    /// What the change is about.
    pub(crate) preview: &'a str,
}

/// The lanes of `view` with their rows, in the view's order.
pub(crate) fn lanes(view: &QueueView) -> Vec<LaneRows<'_>> {
    let retried: HashSet<ItemId> = view
        .lanes
        .iter()
        .flat_map(|lane| &lane.entries)
        .filter_map(|entry| match entry {
            QueueEntry::Item(row) => row.item.retry_of,
            QueueEntry::Provisional(provisional) => provisional.retry_of,
        })
        .collect();
    view.lanes
        .iter()
        .map(|lane| {
            let queued: Vec<ItemId> = lane.queued().map(|item| *item.id.id()).collect();
            LaneRows {
                kind: lane.kind,
                key: lane.key.as_deref(),
                rows: lane
                    .entries
                    .iter()
                    .filter_map(|entry| row(entry, &queued, &retried))
                    .filter(|row| !is_routine(row))
                    .collect(),
            }
        })
        .filter(|lane| !lane.rows.is_empty())
        .collect()
}

/// Finished internal work (session changes, titles) that needs no attention.
fn is_routine(row: &Row<'_>) -> bool {
    matches!(
        row.kind,
        Some(ItemKind::SetPolicy | ItemKind::SetTitle | ItemKind::GenerateTitle)
    ) && matches!(
        row.shown,
        Shown::Item(ItemState::Succeeded | ItemState::Delivered | ItemState::Cancelled)
    )
}

fn row<'a>(entry: &'a QueueEntry, queued: &[ItemId], retried: &HashSet<ItemId>) -> Option<Row<'a>> {
    match entry {
        QueueEntry::Item(found) => {
            let item = &found.item;
            let id = *item.id.id();
            let at = queued.iter().position(|q| *q == id);
            let is_queued = item.state == ItemState::Queued;
            Some(Row {
                key: QueueKey::Item(item.id),
                item: Some(item.id),
                revision: item.revision,
                shown: Shown::Item(item.state),
                failure: item.failure_class,
                kind: Some(item.kind),
                delivery: item.delivery,
                preview: client_present::queue_row_text(entry),
                settled: found.is_settled(),
                intents: &found.pending,
                up: at
                    .and_then(|at| at.checked_sub(1))
                    .and_then(|before| queued.get(before))
                    .copied(),
                down: at.and_then(|at| queued.get(at + 1)).copied(),
                can_edit: is_queued && item.kind == ItemKind::Turn,
                can_steer: is_queued && item.delivery.is_some(),
                can_cancel: is_queued,
                can_retry: matches!(
                    item.state,
                    ItemState::Failed | ItemState::Interrupted | ItemState::Stopped
                ) && !retried.contains(&id),
            })
        }
        QueueEntry::Provisional(provisional) => Some(Row {
            key: QueueKey::Provisional(provisional.intent),
            item: None,
            revision: 0,
            shown: Shown::Sending(provisional.state),
            failure: None,
            kind: provisional.kind,
            delivery: provisional.delivery,
            preview: client_present::queue_row_text(entry),
            settled: false,
            intents: std::slice::from_ref(&provisional.intent),
            up: None,
            down: None,
            can_edit: false,
            can_steer: false,
            can_cancel: false,
            can_retry: false,
        }),
    }
}

/// Changes of `view` held for a stale revision, once each, in lane order.
pub(crate) fn conflicts(view: &QueueView) -> Vec<Conflict<'_>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in view.lanes.iter().flat_map(|lane| &lane.entries) {
        match entry {
            QueueEntry::Item(row) => {
                for intent in &row.conflicts {
                    if seen.insert(*intent) {
                        out.push(Conflict {
                            intent: *intent,
                            preview: &row.item.preview,
                        });
                    }
                }
            }
            QueueEntry::Provisional(provisional)
                if provisional.state == OutboxState::Conflict
                    && seen.insert(provisional.intent) =>
            {
                out.push(Conflict {
                    intent: provisional.intent,
                    preview: &provisional.preview,
                });
            }
            QueueEntry::Provisional(_) => {}
        }
    }
    out
}

/// Items that failed or are held for a conflict, which the closed pane would hide.
pub(crate) fn attention(view: &QueueView) -> usize {
    let failed = lanes(view)
        .iter()
        .flat_map(|lane| &lane.rows)
        .filter(|row| {
            matches!(
                row.shown,
                Shown::Item(ItemState::Failed | ItemState::Interrupted)
            )
        })
        .count();
    failed + conflicts(view).len()
}

/// The rows of `view` as Now, Next and Done, skipping empty ones.
pub(crate) fn sections(view: &QueueView) -> Vec<Section<'_>> {
    use client_present::QueuePhase;
    let rows: Vec<Row<'_>> = lanes(view).into_iter().flat_map(|lane| lane.rows).collect();
    [QueuePhase::Now, QueuePhase::Next, QueuePhase::Done]
        .into_iter()
        .map(|phase| Section {
            phase,
            rows: rows
                .iter()
                .filter(|row| phase_of(row.shown) == phase)
                .cloned()
                .collect(),
        })
        .filter(|section| !section.rows.is_empty())
        .collect()
}

fn phase_of(shown: Shown) -> client_present::QueuePhase {
    match shown {
        Shown::Item(state) => client_present::item_phase(state),
        Shown::Sending(_) => client_present::QueuePhase::Next,
    }
}
