//! Compound live status and composer actions under changing snapshots.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{
    IntentId, MutationKind, PendingState, PendingView, SessionStatus, SyncState, Target, TurnPhase,
    TurnState,
};

use crate::app::{Availability, CommandId, Message};

use super::connected;

#[test]
fn composer_distinguishes_stop_from_send_and_rename() {
    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    let target = Target::Session(session);
    let intent = IntentId::new(1);

    for (kind, state, label, stop) in [
        (
            MutationKind::Stop,
            PendingState::Queued,
            "Stop requested · waiting to send",
            Availability::Disabled("Waiting to send the stop request"),
        ),
        (
            MutationKind::Stop,
            PendingState::InFlight,
            "Stopping…",
            Availability::Disabled("Work is already stopping"),
        ),
        (
            MutationKind::Stop,
            PendingState::Uncertain,
            "Waiting for stop confirmation",
            Availability::Disabled("Waiting for stop confirmation"),
        ),
        (
            MutationKind::SendTurn,
            PendingState::InFlight,
            "Sending…",
            Availability::Ready,
        ),
        (
            MutationKind::RenameSession,
            PendingState::InFlight,
            "Demo content; nothing is sent",
            Availability::Ready,
        ),
    ] {
        Arc::make_mut(&mut app.model).test_pending.insert(
            target,
            PendingView {
                intent,
                kind,
                state,
            },
        );
        assert_eq!(app.composer_status(), label);
        assert_eq!(app.command(CommandId::Stop).availability, stop);
        assert_eq!(app.can_stop(), stop == Availability::Ready);
        assert!(app.show_stop());
        if stop != Availability::Ready {
            drop(app.run_command(CommandId::Stop));
            drop(app.update(Message::Stop));
            assert!(recorder.take().is_empty());
        }
    }
}

#[test]
fn composer_uses_catalog_fallback_until_current_history_can_answer() {
    let (mut app, _) = connected();
    let session = app.active.unwrap();
    let model = Arc::make_mut(&mut app.model);
    let row = model
        .list
        .sessions
        .iter_mut()
        .find(|row| row.id == session)
        .unwrap();
    row.status = SessionStatus::AwaitingApproval;
    let mut view = model.transcripts.remove(&session).unwrap();
    assert!(app.can_stop(), "an unopened session uses catalog status");

    let stopped = Arc::make_mut(&mut view);
    stopped.turns.clear();
    stopped.sync = SyncState::CatchingUp;
    Arc::make_mut(&mut app.model)
        .transcripts
        .insert(session, view);
    assert!(app.can_stop(), "catch-up still needs the catalog fallback");

    let model = Arc::make_mut(&mut app.model);
    Arc::make_mut(model.transcripts.get_mut(&session).unwrap()).sync = SyncState::Live;
    assert!(
        !app.can_stop(),
        "a current transcript has no stoppable response"
    );
}

#[test]
fn a_reported_stop_phase_keeps_the_action_unavailable_after_acknowledgement() {
    let (mut app, _) = connected();
    let session = app.active.unwrap();
    let model = Arc::make_mut(&mut app.model);
    let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
    for turn in &mut view.turns {
        if let TurnState::Running { phase, .. } = &mut Arc::make_mut(turn).state {
            *phase = Some(TurnPhase::Stopping);
        }
    }
    assert!(!app.can_stop());
    assert_eq!(app.composer_status(), "Stopping…");
    assert_eq!(
        app.command(CommandId::Stop).availability,
        Availability::Disabled("Work is already stopping")
    );
    assert!(app.show_stop());
}

#[test]
fn stop_shortcut_is_blocked_by_an_unconfirmed_stop() {
    use iced::event::Status;
    use iced::keyboard::{Event, Key, Location, Modifiers, key};

    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    let shortcut = Event::KeyPressed {
        key: Key::Character(".".into()),
        modified_key: Key::Character(".".into()),
        physical_key: key::Physical::Code(key::Code::Period),
        location: Location::Standard,
        modifiers: Modifiers::COMMAND,
        text: None,
        repeat: false,
    };
    drop(app.key(shortcut.clone(), Status::Ignored));
    let sent = recorder.take_ids();
    assert_eq!(sent.len(), 1);
    Arc::make_mut(&mut app.model).test_pending.insert(
        Target::Session(session),
        PendingView {
            intent: sent[0].0,
            kind: MutationKind::Stop,
            state: PendingState::Uncertain,
        },
    );
    drop(app.key(shortcut, Status::Ignored));
    assert!(recorder.take().is_empty());
}
