//! Close attempt identity and consent gates.
use crate::prelude::*;

use iced::window;

use super::{App, Message, Phase, Prompt};

fn app() -> App {
    App::new(
        crate::model::Model::default(),
        crate::persist::UiState::default(),
        true,
        None,
    )
}

#[test]
fn stale_close_consent_cannot_advance_a_new_attempt() {
    let mut app = app();
    let window = window::Id::unique();
    app.close.active = Some((window, 9));
    app.close.phase = Some(Phase::RiskConsent);
    app.close.consent = Some(4);
    app.layers.set_close_consent(Some(Prompt {
        window,
        attempt: 9,
        consent: 4,
        counts: Some(client_runtime::OutboxWriteCounts {
            memory_only: 1,
            ..client_runtime::OutboxWriteCounts::default()
        }),
        failed: false,
        dirty_layers: 0,
        producer_wait: false,
    }));

    drop(app.close_consent(window, 8, 4, true));

    assert_eq!(app.close.active, Some((window, 9)));
    assert!(matches!(
        app.layers.top(),
        Some(crate::app::Layer::CloseConsent(_))
    ));
}

#[test]
fn stale_prompt_without_matching_layer_cannot_close_window() {
    let mut app = app();
    let window = window::Id::unique();
    app.close.active = Some((window, 11));
    app.close.phase = Some(Phase::RiskConsent);

    drop(app.close_consent(window, 11, 5, true));

    assert_eq!(app.close.active, Some((window, 11)));
}

#[test]
fn stale_risk_consent_cannot_override_a_later_save_failure_prompt() {
    let mut app = app();
    let window = window::Id::unique();
    app.close.active = Some((window, 12));
    app.close.phase = Some(Phase::RiskConsent);
    app.close.next_consent = 3;
    app.close.consent = Some(3);
    app.layers.set_close_consent(Some(Prompt {
        window,
        attempt: 12,
        consent: 3,
        counts: Some(client_runtime::OutboxWriteCounts {
            memory_only: 1,
            ..client_runtime::OutboxWriteCounts::default()
        }),
        failed: false,
        dirty_layers: 0,
        producer_wait: false,
    }));
    app.close.phase = Some(Phase::SaveFailureConsent);
    drop(app.show_close_prompt(window, 12, None, true));

    drop(app.close_consent(window, 12, 3, true));

    assert_eq!(app.close.active, Some((window, 12)));
    assert_eq!(app.close.consent, Some(4));
}

#[test]
fn close_controls_are_explicit_messages() {
    let window = window::Id::unique();
    let keep_open = Message::CloseConsent {
        window,
        attempt: 3,
        consent: 7,
        proceed: false,
    };
    assert!(matches!(
        keep_open,
        Message::CloseConsent { proceed: false, .. }
    ));
}

#[test]
fn close_checkpoint_waits_for_the_ongoing_preferences_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(
        crate::model::Model::default(),
        crate::persist::UiState::default(),
        true,
        Some(dir.path().join("gui-state.json")),
    );
    let window = window::Id::unique();
    drop(app.save());
    drop(app.close_requested(window));
    let (_, attempt) = app.close.active.unwrap();
    assert_eq!(app.close.phase, Some(Phase::WaitingPreferenceWrite));

    drop(app.close_saved(window, attempt, Ok(())));
    assert_eq!(app.close.phase, Some(Phase::WaitingPreferenceWrite));

    drop(app.update(Message::UiStateSaved(Ok(()))));
    assert_eq!(app.close.phase, Some(Phase::Saving));

    drop(app.close_shutdown_finished(window, attempt, Ok(())));
    assert_eq!(app.close.phase, Some(Phase::Saving));
}

#[test]
fn close_with_a_stopped_runtime_requires_consent_even_without_watched_items() {
    let mut app = app();
    app.link = crate::app::Link::Down(crate::app::LinkDown::Stopped);
    let window = window::Id::unique();
    drop(app.close_requested(window));
    let prompt = app.layers.close_consent().unwrap();
    assert!(prompt.failed);
    assert_eq!(prompt.counts.unwrap().unsafe_rows(), 0);

    let (attempt, consent) = (prompt.attempt, prompt.consent);
    drop(app.close_consent(window, attempt, consent, false));
    assert!(!app.close.frozen);
    assert!(app.sink.is_none());
}
