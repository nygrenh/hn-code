//! Intents from snapshots, the composer and client events.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::SessionId;
use client_state::view::{
    Delivery, DeltaPreference, DraftFailure, FailedDraft, FollowMode, Intent, IntentFailure,
    IntentId, Mutation, Q, StopRequest, TurnOverrides,
};

use crate::app::MAX_OPEN;
use crate::app::Message;
use crate::model::Model;

use super::{connected, live_app, snapshot, type_text};

#[test]
fn first_snapshot_selects_the_newest_session_and_opens_it_with_deltas() {
    let (mut app, recorder) = live_app(false);
    drop(app.update(Message::Snapshot(snapshot())));
    let newest = app.model.newest().unwrap();
    assert_eq!(app.active, Some(newest));
    // Offer reads (profiles, modes) go out too; tests::catalog covers them.
    let opened: Vec<_> = recorder
        .take()
        .into_iter()
        .filter(|i| !matches!(i, Intent::Read(_)))
        .collect();
    assert_eq!(
        opened,
        vec![
            Intent::OpenSession {
                session: newest,
                deltas: DeltaPreference::On,
                follow: FollowMode::Live,
            },
            Intent::OpenQueue {
                session: newest,
                include_terminal: crate::queue::RECENT_FINISHED,
            }
        ]
    );
    drop(app.update(Message::Snapshot(snapshot())));
    assert!(
        recorder.take().is_empty(),
        "an opened session is not reopened"
    );
}

#[test]
fn opening_more_than_the_limit_closes_the_least_recent_session() {
    let mut model = crate::demo::model().unwrap();
    let template = model.list.sessions[0].clone();
    model.list.sessions = (0..=MAX_OPEN)
        .map(|n| {
            let mut row = template.clone();
            let mut bytes = [0; 16];
            bytes[0] = 0xee;
            bytes[15] = u8::try_from(n).unwrap();
            row.id = Q::new(template.id.master(), SessionId::from_bytes(bytes));
            row
        })
        .collect();
    let ids: Vec<_> = model.list.sessions.iter().map(|r| r.id).collect();
    let (mut app, recorder) = live_app(false);
    drop(app.update(Message::Snapshot(Arc::new(model))));
    for id in &ids {
        drop(app.update(Message::SelectSession(*id)));
    }
    let closed: Vec<_> = recorder
        .take()
        .into_iter()
        .filter_map(|i| match i {
            Intent::CloseSession(s) => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(closed, vec![ids[0]]);
    assert_eq!(app.opened.len(), MAX_OPEN);
}

#[test]
fn send_submits_the_trimmed_text_as_the_next_turn_and_clears_the_composer() {
    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    type_text(&mut app, "  hello hn-code \n");
    assert!(app.can_send());
    drop(app.update(Message::Send));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::SendTurn {
            session,
            markdown: "hello hn-code".into(),
            overrides: TurnOverrides::default(),
            delivery: Delivery::NextTurn,
        })]
    );
    assert_eq!(app.input.text().trim(), "");
}

#[test]
fn send_ignores_blank_text() {
    let (mut app, recorder) = connected();
    type_text(&mut app, "   ");
    assert!(!app.can_send());
    drop(app.update(Message::Send));
    assert!(recorder.take().is_empty());
}

#[test]
fn send_without_a_runtime_sends_nothing_and_keeps_the_text() {
    let mut app = crate::app::App::new(
        crate::demo::model().unwrap(),
        crate::persist::UiState::default(),
        true,
        None,
    );
    type_text(&mut app, "draft");
    drop(app.update(Message::Send));
    assert_eq!(app.input.text().trim(), "draft");
}

#[test]
fn a_refused_submit_keeps_the_text_and_shows_why() {
    let (mut app, _recorder) = connected();
    app.sink = Some(Arc::new(super::Recorder {
        fail: true,
        ..super::Recorder::default()
    }));
    type_text(&mut app, "hello");
    drop(app.update(Message::Send));
    assert_eq!(app.input.text().trim(), "hello");
    assert!(app.feedback.is_empty(), "no card");
    assert!(crate::tests::shows(&app, "Not sent"));
    type_text(&mut app, "!");
    assert!(!crate::tests::shows(&app, "Not sent"), "editing clears it");
}

#[test]
fn a_session_that_cannot_be_followed_says_so_in_its_conversation_without_a_card() {
    let (mut app, _recorder) = connected();
    app.sink = Some(Arc::new(super::Recorder {
        fail: true,
        ..super::Recorder::default()
    }));
    let other = app.model.list.sessions[1].id;
    app.opened.clear();
    drop(app.update(Message::SelectSession(other)));
    assert!(app.open_failure.is_some());
    assert!(app.feedback.is_empty(), "no card");
    assert!(crate::tests::shows(&app, "The session could not be opened"));
    assert!(crate::tests::shows(&app, "Try again"));
}

#[test]
fn a_failed_send_survives_switching_sessions_and_does_not_replace_another_draft() {
    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    let other = app.model.list.sessions[1].id;
    type_text(&mut app, "hello");
    drop(app.update(Message::Send));
    let draft = recorder.take_ids()[0].0;
    type_text(&mut app, "new draft");
    drop(app.update(Message::SelectSession(other)));
    let mut model = (*app.model).clone();
    model.test_drafts.insert(
        session,
        vec![FailedDraft {
            intent: draft,
            text: Arc::from("hello"),
            failure: DraftFailure::Failed(IntentFailure::NotConnected),
        }],
    );
    drop(app.update(Message::Snapshot(Arc::new(model))));
    drop(app.update(Message::RestoreDraft { session, draft }));
    assert!(app.input.text().trim().is_empty());
    drop(app.update(Message::SelectSession(session)));
    drop(app.update(Message::RestoreDraft { session, draft }));
    assert_eq!(app.input.text().trim(), "new draft");
    app.input = iced::widget::text_editor::Content::new();
    drop(app.update(Message::RestoreDraft { session, draft }));
    assert_eq!(app.input.text().trim(), "hello");
    drop(app.view());
}

#[test]
fn discarding_a_failed_draft_requires_confirmation_of_the_qualified_draft() {
    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    let draft = client_state::view::IntentId::new(1);
    Arc::make_mut(&mut app.model).test_drafts.insert(
        session,
        vec![FailedDraft {
            intent: draft,
            text: Arc::from("Recover the entire message"),
            failure: DraftFailure::Uncertain,
        }],
    );

    drop(app.update(Message::DiscardDraft { session, draft }));
    let owner = app.layers.focus_key().unwrap();
    assert!(recorder.take().is_empty());
    drop(app.update(Message::Confirm(crate::app::ConfirmMsg::Apply(owner))));
    assert_eq!(
        recorder.take(),
        vec![Intent::DiscardFailedDraft { session, draft }]
    );
    drop(app.update(Message::Confirm(crate::app::ConfirmMsg::Apply(owner))));
    assert!(recorder.take().is_empty());
}

#[test]
fn stop_targets_the_running_turn_only_when_one_runs() {
    let (mut app, recorder) = connected();
    let running = app.active.unwrap();
    assert!(app.can_stop());
    drop(app.update(Message::Stop));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::Stop {
            session: running,
            request: StopRequest::RunningTurn,
        })]
    );
    let idle = app.model.list.sessions[1].id;
    drop(app.update(Message::SelectSession(idle)));
    recorder.take();
    assert!(!app.can_stop());
    drop(app.update(Message::Stop));
    assert!(recorder.take().is_empty());
}

#[test]
fn a_stopped_runtime_takes_no_more_intents() {
    let (mut app, recorder) = connected();
    drop(app.update(Message::RuntimeStopped));
    type_text(&mut app, "hello");
    drop(app.update(Message::Send));
    assert!(recorder.take().is_empty());
    assert!(!app.feedback.is_empty());
    drop(app.view());
}

#[test]
fn an_empty_live_model_shows_no_sessions_without_panicking() {
    let (mut app, recorder) = live_app(false);
    drop(app.update(Message::Snapshot(Arc::new(Model::default()))));
    assert!(app.active.is_none());
    assert!(recorder.take().is_empty());
    drop(app.view());
}
