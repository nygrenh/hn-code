//! Toasts for every notify kind, dedupe and bounds, the settings toggles, and focus.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ItemId, Timestamp, TurnId};
use client_state::view::{
    Actor, ApprovalCardState, ApprovalOutcome, ApprovalResolution, ClientEvent, Effects,
    FailureClass, Intent, Notification, NotifyKind, TranscriptEntry,
};

use crate::app::FeedbackMsg;
use crate::app::feedback::Urgency;
use crate::app::feedback::{Window, wants_desktop};
use crate::app::{App, Event, Message};
use crate::persist::UiState;
use crate::settings::{DesktopPolicy, Settings, SettingsMsg};

use super::{connected, pending_approval};

fn notify(app: &mut App, kind: NotifyKind) {
    let row = app.model.list.sessions[0].clone();
    let note = Notification {
        session: row.id,
        project: row.project,
        kind,
    };
    drop(app.update(Message::Client(ClientEvent::Notify(note))));
}

fn finished(n: u8) -> NotifyKind {
    NotifyKind::TurnFinished {
        turn: TurnId::from_bytes([n; 16]),
    }
}

fn failed(n: u8) -> NotifyKind {
    NotifyKind::TurnFailed {
        turn: TurnId::from_bytes([n; 16]),
        class: FailureClass::ProviderTimeout,
    }
}

/// A shell whose window is elsewhere, so the shown session is not being watched.
fn away() -> App {
    let (mut app, _recorder) = connected();
    drop(app.update(Message::Feedback(FeedbackMsg::Focus(Window::Away))));
    app
}

#[test]
fn the_session_in_view_toasts_nothing_while_its_approval_card_is_on_screen() {
    let (mut app, _recorder) = connected();
    notify(&mut app, finished(1));
    assert!(app.feedback.cards().is_empty());
    let approval = pending_approval(&app).1;
    notify(
        &mut app,
        NotifyKind::AwaitingApproval {
            approval,
            tool: "run".into(),
            count: 1,
        },
    );
    assert!(app.feedback.cards().is_empty());
    drop(app.update(Message::Feedback(FeedbackMsg::Focus(Window::Away))));
    notify(&mut app, failed(1));
    assert_eq!(app.feedback.cards().len(), 1);
}

#[test]
fn every_notify_kind_but_a_finished_turn_shows_a_toast() {
    let mut app = away();
    let title = app.model.list.sessions[0].title.clone();
    let approval = pending_approval(&app).1;
    notify(
        &mut app,
        NotifyKind::AwaitingApproval {
            approval,
            tool: "run".into(),
            count: 1,
        },
    );
    notify(&mut app, finished(1));
    notify(&mut app, failed(2));
    notify(
        &mut app,
        NotifyKind::Interrupted {
            item: ItemId::from_bytes([3; 16]),
            effects: Effects::None,
        },
    );
    let shown: Vec<_> = app
        .feedback
        .cards()
        .iter()
        .map(|card| {
            (
                card.event.wording(&app.model).headline.to_string(),
                card.urgency,
            )
        })
        .collect();
    assert_eq!(
        shown.len(),
        2,
        "finished makes none; failed and interrupted coalesce"
    );
    assert_eq!(
        shown[0],
        (
            format!("Waiting for approval · {title}. Requested tool: run"),
            Urgency::Sticky
        )
    );
    assert_eq!(
        shown[1],
        (
            format!("Work was interrupted · {title}. No changes were reported"),
            Urgency::Passing
        )
    );
    assert_eq!(app.feedback.cards()[1].count.get(), 2);
    drop(app.view());
}

#[test]
fn a_finished_turn_makes_no_toast_even_while_away() {
    let mut app = away();
    notify(&mut app, finished(1));
    notify(&mut app, finished(2));
    assert!(app.feedback.cards().is_empty());
}

#[test]
fn repeats_in_one_session_make_one_counted_card_and_the_newest_wins() {
    let mut app = away();
    notify(&mut app, failed(1));
    notify(&mut app, failed(2));
    let [toast] = app.feedback.cards() else {
        panic!("one card for the session")
    };
    assert_eq!(toast.count.get(), 2);
    assert!(matches!(&toast.event, Event::Attention(note) if note.kind == failed(2)));
    let approval = pending_approval(&app).1;
    let ask = NotifyKind::AwaitingApproval {
        approval,
        tool: "run".into(),
        count: 1,
    };
    notify(&mut app, ask.clone());
    notify(&mut app, ask);
    assert_eq!(
        app.feedback.cards().len(),
        2,
        "asks stay apart from failures"
    );
    drop(app.view());
}

#[test]
fn opening_a_toast_selects_its_session_and_dismisses_it() {
    let (mut app, recorder) = connected();
    let other = app.model.list.sessions[1].clone();
    let note = Notification {
        session: other.id,
        project: other.project,
        kind: failed(1),
    };
    drop(app.update(Message::Client(ClientEvent::Notify(note))));
    let id = app.feedback.cards()[0].id();
    drop(app.update(Message::Feedback(FeedbackMsg::Act(id))));
    assert_eq!(app.active, Some(other.id));
    assert!(app.feedback.cards().is_empty());
    assert!(matches!(
        recorder.take().as_slice(),
        [Intent::OpenSession { session, .. }, Intent::CloseQueue(_), Intent::OpenQueue { session: queue, .. }]
            if *session == other.id && *queue == other.id
    ));
}

#[test]
fn an_approval_toast_goes_once_the_snapshot_shows_it_resolved() {
    let (mut app, _recorder) = connected();
    drop(app.update(Message::Feedback(FeedbackMsg::Focus(Window::Away))));
    let (session, approval) = pending_approval(&app);
    let row = app.model.row(session).unwrap().clone();
    let note = Notification {
        session,
        project: row.project,
        kind: NotifyKind::AwaitingApproval {
            approval,
            tool: "write_file".into(),
            count: 1,
        },
    };
    drop(app.update(Message::Client(ClientEvent::Notify(note))));
    drop(app.update(Message::Snapshot(Arc::clone(&app.model))));
    assert_eq!(app.feedback.cards().len(), 1, "still pending");
    let mut model = (*app.model).clone();
    let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
    for turn in &mut view.turns {
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Tool(call) = entry
                && let Some(card) = call.approval.as_mut()
            {
                card.state = ApprovalCardState::Resolved(ApprovalResolution {
                    outcome: ApprovalOutcome::Denied,
                    by: Actor::Master,
                    reason: None,
                    remember_rule: None,
                    at: Timestamp::from_unix_millis(0).unwrap(),
                });
            }
        }
    }
    drop(app.update(Message::Snapshot(Arc::new(model))));
    assert!(app.feedback.cards().is_empty());
}

#[test]
fn an_approval_toast_outlives_an_older_model_and_goes_with_the_last_answer() {
    let mut app = away();
    let session = app.active.unwrap();
    // As a script's calls: known while they wait, gone once answered.
    let publish = |app: &mut App, waiting: bool| {
        let mut model = crate::demo::model().unwrap();
        if !waiting {
            let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
            for turn in &mut view.turns {
                let entries = &mut Arc::make_mut(turn).entries;
                entries.retain(|entry| !matches!(entry, TranscriptEntry::Tool(_)));
            }
            view.index_approvals();
        }
        drop(app.update(Message::Snapshot(Arc::new(model))));
    };
    publish(&mut app, false);
    let ask = NotifyKind::AwaitingApproval {
        approval: client_state::re_exports::ApprovalId::from_bytes([77; 16]),
        tool: "run".into(),
        count: 3,
    };
    notify(&mut app, ask);
    assert_eq!(app.feedback.cards().len(), 1, "the model is older");
    publish(&mut app, true);
    assert_eq!(app.feedback.cards().len(), 1, "another call still waits");
    publish(&mut app, false);
    assert!(app.feedback.cards().is_empty());
}

#[test]
fn the_desktop_policy_updates_the_preferences_checkpoint() {
    let model = crate::demo::model().unwrap();
    let mut app = App::new(model, UiState::default(), true, None);
    drop(app.update(Message::Settings(SettingsMsg::Desktop(DesktopPolicy::Off))));
    assert_eq!(app.capture_ui_state().settings.desktop, DesktopPolicy::Off);
    assert_eq!(Settings::default().desktop, DesktopPolicy::WhenAway);
}

#[test]
fn desktop_notifications_need_the_setting_and_an_unfocused_window() {
    let on = Settings::default();
    let ask = |window| {
        let model = crate::demo::model().unwrap();
        let row = model.list.sessions[0].clone();
        let event = Event::Attention(Notification {
            session: row.id,
            project: row.project,
            kind: failed(1),
        });
        let viewer = crate::app::feedback::Viewer::idle(window);
        let delivery = crate::app::feedback::route(&event, &viewer, &model);
        (delivery, viewer)
    };
    let (delivery, away) = ask(Window::Away);
    assert!(wants_desktop(delivery, on.desktop, &away));
    assert!(!wants_desktop(delivery, DesktopPolicy::Off, &away));
    let (delivery, focused) = ask(Window::Focused);
    assert!(!wants_desktop(delivery, on.desktop, &focused));
    let (mut app, _recorder) = connected();
    assert!(app.feedback.focused());
    drop(app.update(Message::Feedback(FeedbackMsg::Focus(Window::Away))));
    assert!(!app.feedback.focused());
    drop(app.update(Message::Feedback(FeedbackMsg::Focus(Window::Focused))));
    assert!(app.feedback.focused());
}

#[test]
fn desktop_notification_runs_notify_send_with_the_text_as_an_argument() {
    let cmd = crate::app::feedback::desktop_command("run needs approval in x", false, None);
    assert_eq!(cmd.get_program(), "notify-send");
    let args: Vec<_> = cmd.get_args().collect();
    assert_eq!(
        args,
        [
            "--app-name=hn-code",
            "--",
            "hn-code",
            "run needs approval in x"
        ]
    );
    let cmd = crate::app::feedback::desktop_command("x", true, Some(7));
    let args: Vec<_> = cmd.get_args().collect();
    assert_eq!(
        args,
        [
            "--app-name=hn-code",
            "--print-id",
            "--replace-id=7",
            "--",
            "hn-code",
            "x"
        ]
    );
    let cmd = crate::app::feedback::desktop_command("x", true, None);
    assert_eq!(
        cmd.get_args().count(),
        5,
        "no replace id without a previous one"
    );
}

#[test]
fn the_same_session_title_on_two_masters_has_distinct_toast_attribution() {
    use client_state::re_exports::MasterId;
    use client_state::view::Q;

    let mut model = crate::demo::model().unwrap();
    let local = model.masters.first_mut().unwrap();
    local.label = " Studio ".into();
    let mut remote = local.clone();
    remote.id = MasterId::from_static_pub(&[22; 32]);
    remote.label = "Workshop".into();
    let first = model.list.sessions.first().unwrap().clone();
    let mut second = first.clone();
    second.id = Q::new(remote.id, *first.id.id());
    model.masters.push(remote);
    model.list.sessions.push(second.clone());
    model.label_sessions(client_present::re_exports::UtcOffset::UTC);
    for (row, label) in [(first, "Studio"), (second, "Workshop")] {
        let notification = Notification {
            session: row.id,
            project: row.project,
            kind: finished(1),
        };
        let text = crate::app::feedback::describe(&notification, &model);
        assert!(text.contains(row.title.as_str()));
        assert!(text.ends_with(label), "{text}");
    }
}

#[test]
fn a_failed_offers_refresh_shows_in_the_profiles_list_and_makes_no_card() {
    use super::Recorder;

    let (mut app, _recorder) = connected();
    app.sink = Some(Arc::new(Recorder {
        fail: true,
        ..Recorder::default()
    }));
    let master = app.model.masters[0].id;
    assert!(app.refresh_offers(master).is_none());
    assert!(app.refresh_offers(master).is_none());
    assert!(app.feedback.is_empty(), "no card");
    assert!(
        app.composer_status()
            .contains("Model profiles could not be refreshed")
    );
    drop(app.update(Message::Profiles(crate::profiles::ProfilesMsg::Open)));
    assert!(crate::tests::shows(
        &app,
        "Model profiles could not be refreshed"
    ));
}

#[test]
fn returning_to_the_window_retracts_cards_for_the_session_in_view_only() {
    let mut app = away();
    let shown = app.active.unwrap();
    let other = app.model.list.sessions[1].clone();
    notify(&mut app, failed(1));
    let note = Notification {
        session: other.id,
        project: other.project,
        kind: failed(2),
    };
    drop(app.update(Message::Client(ClientEvent::Notify(note))));
    assert_eq!(app.feedback.len(), 2);
    drop(app.update(Message::Feedback(FeedbackMsg::Focus(Window::Focused))));
    let [card] = app.feedback.cards() else {
        panic!("only the card of the session in view goes")
    };
    assert!(matches!(&card.event, Event::Attention(n) if n.session == other.id));
    assert_ne!(other.id, shown);
}

#[test]
fn a_hidden_conversation_keeps_its_cards_though_the_window_is_focused() {
    let (mut app, _recorder) = connected();
    drop(app.update(Message::TogglePane(crate::dock::Pane::Queue)));
    drop(app.update(Message::TogglePane(crate::dock::Pane::Conversation)));
    notify(&mut app, failed(1));
    assert_eq!(app.feedback.len(), 1);
    drop(app.update(Message::TogglePane(crate::dock::Pane::Conversation)));
    assert!(app.feedback.is_empty(), "showing it retracts the card");
}

#[test]
fn passing_cards_get_one_timer_and_a_stale_one_changes_nothing() {
    let mut app = away();
    drop(app.update(Message::Settings(SettingsMsg::Desktop(DesktopPolicy::Off))));
    let before = app.feedback.generation();
    let task = app.update(Message::Client(ClientEvent::Notify(Notification {
        session: app.model.list.sessions[0].id,
        project: app.model.list.sessions[0].project,
        kind: failed(1),
    })));
    assert_eq!(task.units(), 1, "one timer for the earliest deadline");
    assert_ne!(app.feedback.generation(), before);
    let again = app.update(Message::Client(ClientEvent::Notify(Notification {
        session: app.model.list.sessions[0].id,
        project: app.model.list.sessions[0].project,
        kind: failed(2),
    })));
    assert!(again.units() <= 1);
    let stale = app.feedback.generation().wrapping_sub(1);
    drop(app.update(Message::Feedback(FeedbackMsg::Expired(stale))));
    assert_eq!(app.feedback.len(), 1, "a replaced timer is ignored");
}

#[test]
fn desktop_text_leads_with_the_session() {
    let model = crate::demo::model().unwrap();
    let row = model.list.sessions[0].clone();
    let text = |kind| {
        let note = Notification {
            session: row.id,
            project: row.project,
            kind,
        };
        crate::app::feedback::desktop_text(&note, &model)
    };
    let title = crate::labels::session_label(&model, &row, true);
    let approval = NotifyKind::AwaitingApproval {
        approval: client_state::re_exports::ApprovalId::from_bytes([1; 16]),
        tool: "run".into(),
        count: 1,
    };
    let several = NotifyKind::AwaitingApproval {
        approval: client_state::re_exports::ApprovalId::from_bytes([1; 16]),
        tool: "run".into(),
        count: 5,
    };
    let starts = |text: Option<String>, tail: &str| {
        let text = text.unwrap();
        text.starts_with(&title) && text.ends_with(tail)
    };
    assert!(starts(text(approval), ": needs approval for run"));
    assert!(starts(text(several), ": 5 waiting for approval"));
    assert!(starts(text(finished(1)), " finished"));
    assert!(text(failed(1)).unwrap().contains(" failed: "));
}
