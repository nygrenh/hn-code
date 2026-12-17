//! Active inline editing and queue fixtures for the production matrix.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::ItemId;
use client_state::view::{
    Actor, Delivery, Intent, IntentId, ItemKind, ItemState, LaneKind, Q, QueueEntry, QueueItemRow,
    QueueLane, QueueView, SyncState, WorkItemView,
};

use crate::app::{App, Message};
use crate::approvals::{ApprovalMsg, Draft};
use crate::dock::Pane;
use crate::live::IntentSink;
use crate::queue::{QueueMsg, Target};

#[derive(Debug)]
pub(super) struct FixtureSink;

impl IntentSink for FixtureSink {
    fn submit(&self, _: Intent) -> Result<IntentId, Error> {
        Ok(IntentId::new(1))
    }
}

pub(super) fn queue_edit(app: &mut App) {
    let session = app.active.expect("demo session");
    let item = ItemId::from_bytes([6; 16]);
    let at = app.model.row(session).expect("demo session row").created_at;
    let message = WorkItemView {
        id: Q::new(session.master(), item),
        lane: LaneKind::Turn,
        lane_key: None,
        kind: ItemKind::Turn,
        position: 0,
        state: ItemState::Queued,
        failure_class: None,
        effects: None,
        outcome_message: None,
        ended_by: None,
        revision: 1,
        delivery: Some(Delivery::NextTurn),
        overrides: None,
        preview: "Long queued message 👩‍🔬 e\u{301} שלום 漢字 ".repeat(12),
        turn: None,
        retry_of: None,
        submitted_by: Actor::Master,
        submitted_at: at,
        last_edited_by: None,
        updated_at: at,
    };
    Arc::make_mut(&mut app.model).queues.insert(
        session,
        Arc::new(QueueView {
            session,
            loaded: true,
            sync: SyncState::Live,
            change_seq: 1,
            lanes: vec![QueueLane {
                kind: LaneKind::Turn,
                key: None,
                entries: vec![QueueEntry::Item(Box::new(QueueItemRow {
                    item: message,
                    pending: Vec::new(),
                    conflicts: Vec::new(),
                }))],
            }],
        }),
    );
    app.sink = Some(Arc::new(FixtureSink));
    app.workbench.focus(Pane::Queue);
    app.workbench.toggle_maximize(Pane::Queue);
    app.queue_sync();
    drop(app.update(Message::Queue(QueueMsg::Edit(Target {
        session,
        item,
        revision: 1,
    }))));
}

pub(super) fn approval_editor(app: &mut App) {
    let session = app.active.expect("demo session");
    let (_, _, approval) = app
        .model
        .transcript(session)
        .expect("demo transcript")
        .pending_approvals()
        .next()
        .expect("demo pending approval");
    let key = (session, approval.id);
    let model = Arc::make_mut(&mut app.model);
    let view = Arc::make_mut(
        model
            .transcripts
            .get_mut(&session)
            .expect("demo transcript"),
    );
    let active = view.active_leaf.expect("running approval response");
    view.turns.retain(|turn| turn.id == active);
    view.active_path.retain(|turn| *turn == active);
    let turn = Arc::make_mut(view.turns.first_mut().expect("approval response"));
    turn.entries.retain(|entry| {
        matches!(entry, client_state::view::TranscriptEntry::Tool(call)
            if call.approval.as_ref().is_some_and(|approval| approval.id == key.1))
    });
    super::live::show(app, Pane::Conversation);
    app.sink = Some(Arc::new(FixtureSink));
    drop(app.update(Message::Approval(ApprovalMsg::DenyOpen(key))));
    if let Some((_, Draft::Deny(reason))) = app.layers.approval_editor_mut() {
        *reason = "A reason to deny this operation".into();
    }
}
