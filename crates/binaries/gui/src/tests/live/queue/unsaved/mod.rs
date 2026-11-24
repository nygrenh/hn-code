//! Rows whose change is held in memory only are marked "not saved".
use crate::prelude::*;

use std::collections::HashSet;
use std::sync::Arc;

use client_state::view::{
    Delivery, IntentId, ItemKind, ItemState, OutboxPersistence, OutboxState, ProvisionalItem,
    QueueEntry, QueueItemRow,
};

use crate::app::Message;

use super::{item, queue_view, rows, with_queue};

#[test]
fn memory_only_changes_mark_their_rows() {
    let (mut app, _recorder) = with_queue(|session| {
        let provisional = QueueEntry::Provisional(ProvisionalItem {
            intent: IntentId::new(77),
            kind: Some(ItemKind::Turn),
            preview: "a long message".into(),
            delivery: Some(Delivery::NextTurn),
            overrides: None,
            retry_of: None,
            state: OutboxState::Pending,
            persistence: OutboxPersistence::MemoryOnly,
        });
        let edited = QueueEntry::Item(Box::new(QueueItemRow {
            item: item(session, 1, ItemState::Queued, 3),
            pending: vec![IntentId::new(78)],
            conflicts: Vec::new(),
        }));
        queue_view(session, vec![edited, provisional])
    });
    let none = HashSet::new();
    assert!(rows(&app).iter().all(|row| !row.unsaved(&none)));

    let mut model = (*app.model).clone();
    model.unsaved = HashSet::from([IntentId::new(77)]);
    drop(app.update(Message::Snapshot(Arc::new(model))));
    let marked: Vec<bool> = rows(&app)
        .iter()
        .map(|row| row.unsaved(&app.model.unsaved))
        .collect();
    assert_eq!(marked, vec![false, true]);
    drop(app.view());

    let mut model = (*app.model).clone();
    model.unsaved = HashSet::from([IntentId::new(78)]);
    drop(app.update(Message::Snapshot(Arc::new(model))));
    let marked: Vec<bool> = rows(&app)
        .iter()
        .map(|row| row.unsaved(&app.model.unsaved))
        .collect();
    assert_eq!(marked, vec![true, false]);
}
