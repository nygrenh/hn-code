//! Production live-work scenes kept short enough for the narrow viewport.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ApprovalId, ItemId, MasterId, SessionId};
use client_state::view::{
    AttentionEntry, AttentionState, AttentionView, DraftFailure, Effects, FailedDraft, Q,
    SendPreview, TurnPhase, TurnState,
};

use crate::app::App;
use crate::dock::Pane;
use crate::model::{MasterRow, Model};

pub(super) use outbox::offline;

mod outbox;

pub(super) fn activity(app: &mut App) {
    let source = app.active.expect("demo session");
    let row = app.model.row(source).expect("demo session row");
    let at = row.last_activity;
    let project = row.project;
    let other = MasterId::from_bytes([32; 32]);
    let unopened = Q::new(other, SessionId::from_bytes([64; 16]));
    let model = Arc::make_mut(&mut app.model);
    let mut row = model
        .list
        .sessions
        .first()
        .expect("demo session row")
        .clone();
    row.id = unopened;
    row.title = "Remote check".into();
    model.list.sessions.push(row);
    model.masters.push(MasterRow {
        id: other,
        label: "Remote".into(),
        phase: client_state::view::MasterPhase::Ready,
        cached: false,
        max_blob_chunk: None,
    });
    model.attention = AttentionView {
        entries: vec![
            AttentionEntry {
                session: unopened,
                project,
                seq: 2,
                at,
                state: AttentionState::AwaitingApproval {
                    approval: ApprovalId::from_bytes([5; 16]),
                    tool: "Review files".into(),
                    args_preview: "Local worktree".into(),
                    count: 1,
                },
                resolved: None,
            },
            AttentionEntry {
                session: source,
                project,
                seq: 1,
                at,
                state: AttentionState::Interrupted {
                    item: ItemId::from_bytes([9; 16]),
                    effects: Effects::Possible,
                },
                resolved: None,
            },
        ],
        loaded: true,
        followed: true,
    };
    assert!(app.model.transcript(unopened).is_none());
    app.sink = Some(Arc::new(super::inline::FixtureSink));
    show(app, Pane::Activity);
}

pub(super) fn work(app: &mut App) {
    let session = app.active.expect("demo session");
    let model = Arc::make_mut(&mut app.model);
    let view = Arc::make_mut(
        model
            .transcripts
            .get_mut(&session)
            .expect("demo transcript"),
    );
    let first = Arc::make_mut(view.turns.first_mut().expect("completed demo response"));
    first.entries.clear();
    let TurnState::Finished(finish) = &mut first.state else {
        panic!("demo response is finished");
    };
    finish.effects = Some(Effects::Possible);
    finish.cleanup_incomplete = true;
    let current = Arc::make_mut(view.turns.last_mut().expect("running demo response"));
    current.entries.clear();
    current.state = TurnState::Running {
        phase: Some(TurnPhase::QueuedForModel),
        ahead: Some(2),
        round: 3,
        since: current.started_at,
    };
    app.sink = Some(Arc::new(super::inline::FixtureSink));
    show(app, Pane::Conversation);
}

pub(super) fn delivery(app: &mut App) {
    let session = app.active.expect("offline session");
    let first = app
        .model
        .snapshot
        .master(session.master())
        .and_then(|master| {
            master
                .outbox()
                .iter()
                .find(|row| matches!(row.send_preview, Some(SendPreview::Unsent(_))))
        })
        .expect("queued offline send");
    let Some(SendPreview::Unsent(text)) = &first.send_preview else {
        panic!("fresh offline send keeps its preview");
    };
    let recovery = FailedDraft {
        intent: first.intent,
        text: Arc::from(text.as_str()),
        failure: DraftFailure::Uncertain,
    };
    Arc::make_mut(&mut app.model)
        .test_drafts
        .insert(session, vec![recovery]);
    show(app, Pane::Conversation);
}

pub(super) fn show(app: &mut App, pane: Pane) {
    app.workbench.focus(pane);
    app.workbench.toggle_maximize(pane);
}
