//! Pasted invites, pairing events and secret redaction.
use crate::prelude::*;

use super::*;

#[test]
fn pasted_invite_becomes_a_gui_pairing_request() {
    let invite: Invite = invite::parse(&secret(&uri()), "", " laptop ").unwrap();
    assert_eq!(invite.master_key.master_id(), master());
    assert_eq!(invite.label, "Home");
    assert_eq!(invite.endpoints, vec![String::from("wss://host:7000")]);
    assert_eq!(invite.ticket.invite_id, invite_id());
    assert_eq!(invite.ticket.device_name, "laptop");
    assert_eq!(invite.ticket.device_kind, DeviceKind::Gui);
    let mut bytes = [0; 16];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::try_from(i * 0x11).unwrap();
    }
    assert_eq!(
        invite.ticket.code,
        client_state::view::PairingSecret::from_bytes(bytes)
    );
}

#[test]
fn typed_label_overrides_the_invite_label() {
    let invite = invite::parse(&secret(&uri()), "Office", "laptop").unwrap();
    assert_eq!(invite.label, "Office");
}

#[test]
fn malformed_invites_are_refused_locally_without_echoing_the_code() {
    let good = uri();
    let key = "11".repeat(32);
    let cases = [
        good.replace("hn-code://pair?", "https://pair?"),
        good.replace(&format!("&code={CODE_HEX}"), ""),
        good.replace(CODE_HEX, &format!("{CODE_HEX}ff")),
        good.replace(CODE_HEX, "00112233445566778899aabbccddeezz"),
        good.replace("&endpoint=wss%3A%2F%2Fhost%3A7000", ""),
        format!("{good}&master={}", "22".repeat(32)),
        good.replace(&key, &"1".repeat(63)),
        good.replace("label=Home", "label=%zz"),
        good.replace(&invite_id().to_string(), "not-a-uuid"),
    ];
    for case in cases {
        let error = invite::parse(&secret(&case), "", "laptop").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Usage, "{case}");
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains(CODE_HEX), "code echoed: {shown}");
    }
    let long = "x".repeat(65);
    invite::parse(&secret(&uri()), &long, "laptop").unwrap_err();
    invite::parse(&secret(&uri()), "", "  ").unwrap_err();
}

#[test]
fn submitting_for_a_registered_master_sends_pair_and_clears_the_field() {
    let (mut app, recorder) = app_with(Some(MasterPhase::PairingRequired));
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::InviteText(secret(&uri())));
    submit(&mut app);
    let sent = recorder.take();
    let [Intent::Pair { master: to, ticket }] = sent.as_slice() else {
        panic!("expected one pair intent, got {sent:?}");
    };
    assert_eq!(*to, master());
    assert_eq!(ticket.invite_id, invite_id());
    assert_eq!(ticket.device_kind, DeviceKind::Gui);
    assert!(app.layers.add_draft().unwrap().values().uri.is_blank());
    assert_eq!(app.connection.pairing, Some(master()));
}

#[test]
fn malformed_submit_sends_nothing_and_keeps_the_link_for_correction() {
    let (mut app, recorder) = app_with(Some(MasterPhase::PairingRequired));
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::InviteText(secret(LINK)));
    submit(&mut app);
    assert!(recorder.take().is_empty());
    assert!(!app.layers.add_draft().unwrap().values().uri.is_blank());
    assert!(
        app.layers.add_draft().is_some(),
        "the form stays for another paste"
    );
    assert!(app.layers.add_draft().unwrap().attempted);
    let why =
        crate::connection::connect_blocked(&app.connection, app.layers.add_draft().unwrap(), true)
            .unwrap();
    assert!(why.contains("incomplete or damaged"), "{why}");
    assert!(!why.contains(CODE_HEX));
    assert_eq!(app.connection.pairing, None);
}

#[test]
fn a_new_master_without_a_running_client_is_refused() {
    let (mut app, recorder) = app_with(None);
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::InviteText(secret(&uri())));
    submit(&mut app);
    assert!(recorder.take().is_empty());
    assert!(app.layers.add_draft().unwrap().values().uri.is_blank());
    assert!(status(&app).contains("Restart hn-code"));
    assert_eq!(app.connection.pairing, None);
}

#[test]
fn secrets_never_appear_in_debug_output() {
    let (mut app, _recorder) = app_with(Some(MasterPhase::Ready));
    send(&mut app, ConnMsg::AddOpen);
    let typed = ConnMsg::InviteText(secret(&uri()));
    assert!(!format!("{:?}", Message::Connection(typed.clone())).contains(CODE_HEX));
    send(&mut app, typed);
    assert!(!format!("{:?}", app.connection).contains(CODE_HEX));
    let invite = invite::parse(&secret(&uri()), "", "laptop").unwrap();
    assert!(!format!("{invite:?}").contains(CODE_HEX));
    send(&mut app, ConnMsg::Show(master()));
    send(&mut app, ConnMsg::AddCancel);
    let new = NewInvite {
        id: invite_id(),
        expires_at: at(),
        link: secret(LINK),
    };
    assert!(!format!("{new:?}").contains(CODE_HEX));
    send(&mut app, ConnMsg::ConnectDevice);
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    let binding = app.device_submission_binding(IntentId::new(3)).unwrap();
    app.device_created(binding, new);
    assert!(!format!("{app:?}").contains(CODE_HEX));
}

#[test]
fn paired_event_finishes_pairing_and_selects_the_master() {
    let (mut app, recorder) = app_with(Some(MasterPhase::PairingRequired));
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::InviteText(secret(&uri())));
    submit(&mut app);
    recorder.take();
    let paired = ClientEvent::Paired {
        master: master(),
        device: own_device(),
        device_name: String::from("laptop"),
    };
    let task = app.connection_event(paired);
    assert!(matches!(task, crate::connection::Routed::Handled(_)));
    assert_eq!(app.connection.pairing, None);
    assert_eq!(status(&app), "Connected to Home as laptop.");
    send(&mut app, ConnMsg::Select(master()));
    assert_eq!(app.connection.selected(), Some(master()));
}

#[test]
fn refused_invite_is_reported() {
    let (mut app, _recorder) = app_with(Some(MasterPhase::PairingRequired));
    app.connection.pairing = Some(master());
    let failure = RpcFailure {
        code: RpcCode::Unauthorized,
        message: String::from("pairing rejected"),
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
    assert_eq!(app.connection.pairing, None);
    let text = status(&app);
    assert!(text.contains("did not accept the connection"), "{text}");
    assert!(!text.contains("pairing rejected"), "{text}");
}

#[test]
fn terminal_phase_while_pairing_stops_it() {
    let (mut app, _recorder) = app_with(Some(MasterPhase::PairingRequired));
    app.connection.pairing = Some(master());
    event(
        &mut app,
        ClientEvent::Connection {
            master: master(),
            phase: MasterPhase::WrongMaster,
        },
    );
    assert_eq!(app.connection.pairing, None);
    assert!(status(&app).contains("master identity does not match"));
}

#[test]
fn pairing_required_points_to_the_masters_pane() {
    let (mut app, _recorder) = app_with(Some(MasterPhase::PairingRequired));
    event(&mut app, ClientEvent::PairingRequired { master: master() });
    assert!(
        app.notices
            .latest_text()
            .as_deref()
            .unwrap()
            .contains("Pair this device")
    );
}

#[test]
fn pairing_completion_preserves_a_replacement_connection_form() {
    let (mut app, recorder) = app_with(Some(MasterPhase::PairingRequired));
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::InviteText(secret(&uri())));
    submit(&mut app);
    recorder.take();
    let original = app.layers.add_draft_id().unwrap();
    send(&mut app, ConnMsg::AddCancel);
    send(&mut app, ConnMsg::AddOpen);
    let replacement = app.layers.add_draft_id().unwrap();
    assert_ne!(original, replacement);
    send(&mut app, ConnMsg::InviteText(secret("new link draft")));
    event(
        &mut app,
        ClientEvent::Paired {
            master: master(),
            device: own_device(),
            device_name: "laptop".into(),
        },
    );
    assert_eq!(app.layers.add_draft_id(), Some(replacement));
    assert_eq!(
        app.layers.add_draft().unwrap().values().uri.expose(),
        "new link draft"
    );
}

#[test]
fn pairing_started_by_setup_does_not_open_masters() {
    let (mut app, recorder) = app_with(Some(MasterPhase::PairingRequired));
    app.setup.starting_here = true;
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::InviteText(secret(&uri())));
    submit(&mut app);
    recorder.take();
    send(&mut app, ConnMsg::Close);
    event(
        &mut app,
        ClientEvent::Paired {
            master: master(),
            device: own_device(),
            device_name: "laptop".into(),
        },
    );
    assert!(!app.layers.masters());
    assert!(!app.setup.starting_here);
}

#[test]
fn pairing_started_elsewhere_still_opens_masters() {
    let (mut app, recorder) = app_with(Some(MasterPhase::PairingRequired));
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::InviteText(secret(&uri())));
    submit(&mut app);
    recorder.take();
    send(&mut app, ConnMsg::Close);
    event(
        &mut app,
        ClientEvent::Paired {
            master: master(),
            device: own_device(),
            device_name: "laptop".into(),
        },
    );
    assert!(app.layers.masters());
}
