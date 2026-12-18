//! Connect flow states: choice, link validation, local start and failures.
use crate::prelude::*;

use crate::connection::{connect_blocked, connect_primary};

use super::*;

#[test]
fn demo_and_runtime_failure_do_not_open_the_masters_pane_or_setup() {
    let mut app = App::new(Model::default(), UiState::default(), true, None);
    assert!(!app.layers.masters());
    assert!(!app.setup_needed());
    drop(
        app.update(Message::Started(Err(std::sync::Arc::new(gui_err!(
            Runtime,
            "registry unavailable"
        ))))),
    );
    assert!(!app.layers.masters());
    assert!(!app.setup_needed());
}

#[test]
fn the_local_choice_is_the_default_and_needs_no_link() {
    let (mut app, _) = app_with(None);
    send(&mut app, ConnMsg::AddOpen);
    app.connection.local_data_dir = Some("/data".into());
    assert_eq!(
        app.layers.add_draft().unwrap().values().mode,
        ConnectMode::Local
    );
    assert_eq!(
        connect_blocked(&app.connection, app.layers.add_draft().unwrap(), true),
        None
    );
    assert_eq!(
        connect_primary(app.layers.add_draft().unwrap()),
        "Start master and connect"
    );
    assert!(connect_blocked(&app.connection, app.layers.add_draft().unwrap(), false).is_some());
    app.connection.local_data_dir = None;
    assert!(connect_blocked(&app.connection, app.layers.add_draft().unwrap(), true).is_some());
}

#[test]
fn the_remote_choice_validates_the_link_before_connecting() {
    let (mut app, recorder) = app_with(None);
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::ConnectMode(ConnectMode::Remote));
    assert_eq!(connect_primary(app.layers.add_draft().unwrap()), "Connect");
    let blocked = connect_blocked(&app.connection, app.layers.add_draft().unwrap(), true);
    assert_eq!(blocked, Some("Paste a connection link to continue"));
    send(&mut app, ConnMsg::InviteText(secret("https://example.com")));
    let blocked = connect_blocked(&app.connection, app.layers.add_draft().unwrap(), true).unwrap();
    assert!(blocked.contains("not a connection link"), "{blocked}");
    send(
        &mut app,
        ConnMsg::InviteText(secret("hn-code://pair?key=zz")),
    );
    let blocked = connect_blocked(&app.connection, app.layers.add_draft().unwrap(), true).unwrap();
    assert!(blocked.contains("incomplete or damaged"), "{blocked}");
    assert!(!blocked.contains("zz"));
    send(&mut app, ConnMsg::ConnectGo);
    assert!(recorder.take().is_empty(), "a blocked press sends nothing");
    assert!(app.layers.add_draft().unwrap().attempted);
    send(&mut app, ConnMsg::InviteText(secret(&uri())));
    assert_eq!(
        connect_blocked(&app.connection, app.layers.add_draft().unwrap(), true),
        None
    );
    drop(app.view());
}

#[test]
fn the_link_is_hidden_until_asked_and_the_field_view_builds() {
    let (mut app, _) = app_with(None);
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::ConnectMode(ConnectMode::Remote));
    assert!(!app.layers.add_draft().unwrap().reveal);
    send(&mut app, ConnMsg::ToggleReveal);
    assert!(app.layers.add_draft().unwrap().reveal);
    send(&mut app, ConnMsg::AddOpen);
    drop(app.view());
}

#[test]
fn a_failed_pair_keeps_the_typed_names_for_another_try() {
    let (mut app, _) = app_with(Some(MasterPhase::PairingRequired));
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::LabelText("Office".into()));
    send(&mut app, ConnMsg::DeviceNameText("desk".into()));
    send(&mut app, ConnMsg::InviteText(secret(&uri())));
    submit(&mut app);
    assert!(app.layers.add_draft().unwrap().values().uri.is_blank());
    assert_eq!(app.layers.add_draft().unwrap().values().label, "Office");
    assert_eq!(app.layers.add_draft().unwrap().values().device_name, "desk");
}

#[test]
fn local_start_failure_allows_retry_and_stale_results_are_ignored() {
    let (mut app, _) = app_with(None);
    send(&mut app, ConnMsg::AddOpen);
    app.connection.starting_local = true;
    send(&mut app, ConnMsg::LocalStarted(Err(failure("timed out"))));
    assert!(!app.connection.starting_local);
    assert!(status(&app).contains("did not start"));
    assert!(status(&app).contains("timed out"));
    send(&mut app, ConnMsg::LocalStarted(Ok(secret(&uri()))));
    assert!(app.layers.add_draft().unwrap().values().uri.is_blank());
    assert!(app.connection.pairing.is_none());
}

#[test]
fn a_started_local_master_is_paired_under_a_friendly_name() {
    let (mut app, _) = app_with(None);
    send(&mut app, ConnMsg::AddOpen);
    app.connection.starting_local = true;
    app.connection.local_form = app.layers.add_draft_id();
    send(&mut app, ConnMsg::LocalStarted(Ok(secret(&uri()))));
    assert_eq!(
        app.layers.add_draft().unwrap().values().label,
        "This computer"
    );
    assert!(!app.connection.starting_local);
}

#[test]
fn keeping_the_window_open_resumes_a_local_start_that_finished_during_close() {
    let (mut app, recorder) = app_with(Some(MasterPhase::PairingRequired));
    send(&mut app, ConnMsg::AddOpen);
    app.layers.add_draft_mut().unwrap().values_mut().label = String::from("Fixture");
    app.connection.starting_local = true;
    app.connection.local_form = app.layers.add_draft_id();
    let window = iced::window::Id::unique();
    drop(app.update(Message::CloseRequested(window)));
    assert!(app.connection.starting_local);
    assert!(app.layers.close_consent().is_none());

    send(&mut app, ConnMsg::LocalStarted(Ok(secret(&uri()))));
    assert!(!app.connection.starting_local);
    assert!(app.layers.add_draft().unwrap().values().uri.is_blank());
    assert!(app.connection.pairing.is_none());
    assert!(recorder.take().is_empty());
    let prompt = *app.layers.close_consent().unwrap();

    drop(app.update(Message::CloseConsent {
        window,
        attempt: prompt.attempt,
        consent: prompt.consent,
        proceed: false,
    }));
    assert_eq!(app.connection.pairing, Some(master()));
    assert!(matches!(
        recorder.take().as_slice(),
        [Intent::Pair { master: paired, .. }] if *paired == master()
    ));
}

#[test]
fn failed_credential_save_unlocks_pairing_and_explains() {
    let (mut app, _) = app_with(None);
    app.connection.pairing = Some(master());
    send(&mut app, ConnMsg::CredentialSaveFailed(master()));
    assert!(app.connection.pairing.is_none());
    assert!(status(&app).contains("paste a new connection link"));
    assert!(
        app.latest_card_text()
            .as_deref()
            .unwrap()
            .contains("could not be saved")
    );
}

#[test]
fn a_failed_credential_save_is_inline_only_while_masters_is_open() {
    let (mut app, _) = app_with(None);
    app.layers.set_masters(true);
    send(&mut app, ConnMsg::CredentialSaveFailed(master()));
    assert!(app.feedback.is_empty(), "no card");
    assert!(status(&app).contains("paste a new connection link"));
}

#[test]
fn pairing_refusals_are_plain_text() {
    let (mut app, _) = app_with(Some(MasterPhase::PairingRequired));
    let failure = RpcFailure {
        code: RpcCode::Unauthorized,
        message: String::from("pairing code mismatch (E_PAIR_7)"),
        retry_after_ms: None,
        detail: RpcFailureDetail::None,
    };
    event(
        &mut app,
        ClientEvent::PairingFailed {
            master: master(),
            failure,
        },
    );
    let text = status(&app);
    assert!(
        text.contains("Home did not accept the connection"),
        "{text}"
    );
    assert!(text.contains("create a new one"), "{text}");
    assert!(!text.contains("E_PAIR_7"));
}
