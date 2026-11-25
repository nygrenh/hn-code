//! First-launch transitions and failed startup leave recovery available.
use crate::prelude::*;

use super::*;

#[test]
fn demo_and_runtime_failure_do_not_open_first_launch() {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    assert!(!app.connection.setup);
    assert!(!app.connection.open);
    drop(app.update(Message::Started(Err("registry unavailable".into()))));
    assert!(!app.connection.setup);
    assert!(!app.connection.open);
}

#[test]
fn pairing_waits_for_persistence_before_opening_models() {
    let (mut app, _) = app_with(None);
    app.connection.setup = true;
    app.connection.open = true;
    app.connection.pairing = Some(master());
    event(
        &mut app,
        ClientEvent::Paired {
            master: master(),
            device_name: "laptop".into(),
            device: own_device(),
        },
    );
    assert!(app.connection.setup);
    assert_eq!(app.connection.pairing, Some(master()));
    send(&mut app, ConnMsg::StartLocal);
    send(&mut app, ConnMsg::SetupConnect);
    assert!(!app.connection.starting_local);
    assert!(!app.connection.add.open);
    assert!(app.profiles.is_none());
    drop(app.update(Message::RuntimeNotice(
        "device key could not be saved".into(),
    )));
    assert!(app.connection.setup);
    send(&mut app, ConnMsg::CredentialSaved(master()));
    assert!(!app.connection.setup);
    assert!(!app.connection.open);
    assert_eq!(app.profiles.as_ref().unwrap().master, Some(master()));
}

#[test]
fn local_start_failure_allows_retry_and_stale_results_are_ignored() {
    let (mut app, _) = app_with(None);
    app.connection.setup = true;
    app.connection.starting_local = true;
    send(&mut app, ConnMsg::LocalStarted(Err("timed out".into())));
    assert!(!app.connection.starting_local);
    assert!(app.connection.setup);
    assert!(status(&app).contains("timed out"));
    send(&mut app, ConnMsg::LocalStarted(Ok(secret(&uri()))));
    assert!(app.connection.add.uri.is_blank());
    assert!(app.connection.pairing.is_none());
    send(&mut app, ConnMsg::SetupConnect);
    assert!(app.connection.add.open);
}

#[test]
fn closing_during_local_start_waits_for_the_startup_result() {
    let (mut app, _) = app_with(None);
    app.connection.setup = true;
    app.connection.starting_local = true;
    let window = iced::window::Id::unique();
    drop(app.update(Message::CloseRequested(window)));
    assert_eq!(app.connection.close_after_start, Some(window));
    assert!(app.connection.starting_local);
    send(&mut app, ConnMsg::LocalStarted(Ok(secret(&uri()))));
    assert!(!app.connection.starting_local);
    assert!(app.connection.close_after_start.is_none());
    assert!(app.connection.add.uri.is_blank());
    assert!(app.connection.pairing.is_none());
}

#[test]
fn failed_credential_save_keeps_setup_and_unlocks_pairing_retry() {
    let (mut app, _) = app_with(None);
    app.connection.setup = true;
    app.connection.pairing = Some(master());
    send(
        &mut app,
        ConnMsg::CredentialSaveFailed(master(), "disk full".into()),
    );
    assert!(app.connection.setup);
    assert!(app.connection.pairing.is_none());
    assert!(app.profiles.is_none());
    assert!(status(&app).contains("paste a new connection link"));
    send(&mut app, ConnMsg::SetupConnect);
    assert!(app.connection.add.open);
}
