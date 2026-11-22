//! Intents from snapshots, approval buttons, the composer and client events.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ProjectId, SessionId, Timestamp};
use client_state::view::{
    Actor, ApprovalCardState, ApprovalDecision, ApprovalOutcome, ApprovalResolution, ApprovalState,
    ClientEvent, Delivery, DeltaPreference, FollowMode, Intent, IntentFailure, IntentId,
    IntentStatus, Mutation, Notification, NotifyKind, Q, StopRequest, TranscriptEntry,
    TurnOverrides,
};

use crate::app::Message;
use crate::app::{MAX_OPEN, MAX_PENDING};
use crate::model::Model;
use crate::notify::MAX_TOASTS;

use super::{connected, live_app, pending_approval, snapshot, type_text};

#[test]
fn first_snapshot_selects_the_newest_session_and_opens_it_with_deltas() {
    let (mut app, recorder) = live_app(false);
    drop(app.update(Message::Snapshot(snapshot())));
    let newest = app.model.newest().unwrap();
    assert_eq!(app.active, Some(newest));
    assert_eq!(
        recorder.take(),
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
fn approve_button_sends_respond_approval_once() {
    let (mut app, recorder) = connected();
    let (session, approval) = pending_approval(&app);
    drop(app.view());
    drop(app.update(Message::Approve(session, approval)));
    drop(app.update(Message::Approve(session, approval)));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::RespondApproval {
            session,
            approval,
            decision: ApprovalDecision::Approve,
            remember: None,
        })]
    );
    assert!(app.responding.contains(&(session, approval)));
    drop(app.view());
}

#[test]
fn deny_button_sends_a_deny_with_an_empty_reason() {
    let (mut app, recorder) = connected();
    let (session, approval) = pending_approval(&app);
    drop(app.update(Message::Deny(session, approval)));
    let sent = recorder.take();
    assert!(matches!(
        sent.as_slice(),
        [Intent::Mutate(Mutation::RespondApproval {
            decision: ApprovalDecision::Deny { reason },
            remember: None,
            ..
        })] if reason.is_empty()
    ));
}

#[test]
fn resolved_approval_in_a_newer_snapshot_clears_answering() {
    let (mut app, _recorder) = connected();
    let (session, approval) = pending_approval(&app);
    drop(app.update(Message::Approve(session, approval)));
    let mut model = (*app.model).clone();
    let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
    for turn in &mut view.turns {
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Tool(call) = entry
                && let Some(card) = call.approval.as_mut()
            {
                card.state = ApprovalCardState::Resolved(ApprovalResolution {
                    outcome: ApprovalOutcome::Approved,
                    by: Actor::Master,
                    reason: None,
                    remember_rule: None,
                    at: Timestamp::from_unix_millis(0).unwrap(),
                });
            }
        }
    }
    drop(app.update(Message::Snapshot(Arc::new(model))));
    assert!(app.responding.is_empty());
    drop(app.view());
}

#[test]
fn late_answer_shows_already_answered_and_reenables_the_card() {
    let (mut app, _recorder) = connected();
    let (session, approval) = pending_approval(&app);
    drop(app.update(Message::Approve(session, approval)));
    let failed = IntentStatus::Failed(IntentFailure::ApprovalResolved {
        state: ApprovalState::Denied,
        by: None,
    });
    let id = *app.pending.keys().next().unwrap();
    drop(app.update(Message::Client(ClientEvent::Intent { id, status: failed })));
    assert!(app.responding.is_empty());
    assert!(app.notice.as_deref().unwrap().contains("already answered"));
    assert!(app.pending.is_empty());
}

#[test]
fn send_submits_the_trimmed_text_as_the_next_turn_and_clears_the_composer() {
    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    type_text(&mut app, "  hello tau \n");
    assert!(app.can_send());
    drop(app.update(Message::Send));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::SendTurn {
            session,
            markdown: "hello tau".into(),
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
    assert!(app.pending.is_empty());
}

#[test]
fn a_refused_submit_keeps_the_text_and_shows_why() {
    let (mut app, _recorder) = live_app(true);
    drop(app.update(Message::Snapshot(snapshot())));
    type_text(&mut app, "hello");
    drop(app.update(Message::Send));
    assert_eq!(app.input.text().trim(), "hello");
    assert!(app.notice.is_some());
}

#[test]
fn a_failed_send_puts_the_text_back_into_an_empty_composer() {
    let (mut app, _recorder) = connected();
    type_text(&mut app, "hello");
    drop(app.update(Message::Send));
    let id = *app.pending.keys().next().unwrap();
    let status = IntentStatus::Failed(IntentFailure::NotConnected);
    drop(app.update(Message::Client(ClientEvent::Intent { id, status })));
    assert_eq!(app.input.text().trim(), "hello");
    assert!(app.notice.as_deref().unwrap().contains("not sent"));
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
fn tracked_intents_are_bounded() {
    let (mut app, _recorder) = connected();
    for _ in 0..=MAX_PENDING {
        type_text(&mut app, "x");
        drop(app.update(Message::Send));
    }
    assert_eq!(app.pending.len(), MAX_PENDING);
    assert!(!app.pending.contains_key(&IntentId::new(1)));
}

#[test]
fn an_approval_notification_shows_a_toast_that_opens_its_session() {
    let (mut app, recorder) = connected();
    let other = app.model.list.sessions[1].clone();
    let note = Notification {
        session: other.id,
        project: other.project,
        kind: NotifyKind::AwaitingApproval {
            approval: pending_approval(&app).1,
            tool: "run".into(),
        },
    };
    drop(app.update(Message::Client(ClientEvent::Notify(note))));
    let toast = app.toasts.shown()[0].clone();
    assert_eq!(toast.text, format!("run needs approval in {}", other.title));
    drop(app.view());
    drop(app.update(Message::OpenToast(toast.id)));
    assert_eq!(app.active, Some(other.id));
    assert!(app.toasts.shown().is_empty());
    assert!(matches!(
        recorder.take().as_slice(),
        [Intent::OpenSession { session, .. }, Intent::CloseQueue(_), Intent::OpenQueue { session: queue, .. }]
            if *session == other.id && *queue == other.id
    ));
}

#[test]
fn toasts_keep_only_the_newest() {
    let (mut app, _recorder) = connected();
    let row = app.model.list.sessions[0].clone();
    for _ in 0..MAX_TOASTS + 2 {
        let note = Notification {
            session: row.id,
            project: ProjectId::from_bytes([0; 16]),
            kind: NotifyKind::TurnFinished {
                turn: client_state::re_exports::TurnId::from_bytes([1; 16]),
            },
        };
        drop(app.update(Message::Client(ClientEvent::Notify(note))));
    }
    let shown = app.toasts.shown();
    assert_eq!(shown.len(), MAX_TOASTS);
    let first = shown.first().unwrap().id;
    drop(app.update(Message::DismissToast(first)));
    assert_eq!(app.toasts.shown().len(), MAX_TOASTS - 1);
}

#[test]
fn a_stopped_runtime_takes_no_more_intents() {
    let (mut app, recorder) = connected();
    drop(app.update(Message::RuntimeStopped));
    type_text(&mut app, "hello");
    drop(app.update(Message::Send));
    assert!(recorder.take().is_empty());
    assert!(app.notice.is_some());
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
