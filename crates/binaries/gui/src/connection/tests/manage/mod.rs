//! Connect, auto-connect, removal, devices and invites.
use crate::prelude::*;

use super::*;

#[test]
fn selecting_a_ready_master_lists_devices_and_invites() {
    let (mut app, recorder) = app_with(Some(MasterPhase::Ready));
    send(&mut app, ConnMsg::Show(master()));
    assert!(app.layers.masters());
    assert_eq!(
        recorder.take(),
        vec![
            Intent::Read(ReadRequest::ListDevices(master())),
            Intent::Read(ReadRequest::ListInvites(master())),
        ]
    );
}

#[test]
fn an_offline_master_lists_once_it_is_ready() {
    let (mut app, recorder) = app_with(Some(MasterPhase::Disconnected));
    send(&mut app, ConnMsg::Show(master()));
    assert!(recorder.take().is_empty());
    event(
        &mut app,
        ClientEvent::Connection {
            master: master(),
            phase: MasterPhase::Ready,
        },
    );
    assert_eq!(recorder.take().len(), 2);
}

#[test]
fn connect_now_sends_connect() {
    let (mut app, recorder) = app_with(Some(MasterPhase::Disconnected));
    send(&mut app, ConnMsg::Connect(master()));
    assert_eq!(recorder.take(), vec![Intent::Connect(master())]);
}

#[test]
fn device_list_reply_marks_this_device_and_renders() {
    let (mut app, _recorder) = selected(vec![
        device(own_device(), true),
        device(other_device(), false),
    ]);
    let detail = app.connection.detail.as_ref().unwrap();
    let devices = detail.devices.as_ref().unwrap();
    assert!(devices[0].this_device);
    assert_eq!(detail.invites.as_deref(), Some(&[][..]));
    drop(app.view());
    send(
        &mut app,
        ConnMsg::RevokeAsk(client_state::view::Q::new(master(), own_device())),
    );
    drop(app.view());
}

#[test]
fn rename_sends_rename_device_and_refuses_an_empty_name() {
    let (mut app, recorder) = selected(vec![device(other_device(), false)]);
    send(&mut app, ConnMsg::RenameStart(other_device()));
    let owner = app.layers.focus_key().unwrap();
    let save = ConnMsg::DeviceName(super::super::NameMsg::Save(owner));
    send(
        &mut app,
        ConnMsg::DeviceName(super::super::NameMsg::Edit(owner, "  ".into())),
    );
    send(&mut app, save.clone());
    assert!(recorder.take().is_empty());
    assert_eq!(app.layers.focus_key(), Some(owner));
    send(
        &mut app,
        ConnMsg::DeviceName(super::super::NameMsg::Edit(owner, "tablet".into())),
    );
    send(&mut app, save);
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::RenameDevice {
            master: master(),
            device: other_device(),
            name: String::from("tablet"),
        })]
    );
    let mut renamed = device(other_device(), false);
    renamed.name = String::from("tablet");
    finish_action(
        &mut app,
        3,
        &Mutation::RenameDevice {
            master: master(),
            device: other_device(),
            name: "tablet".into(),
        },
        IntentStatus::Completed(IntentReply::Device(Box::new(renamed), Replayed::No)),
    );
    let devices = app.connection.detail.as_ref().unwrap().devices.clone();
    assert_eq!(devices.unwrap()[0].name, "tablet");
}

#[test]
fn revoking_the_last_device_shows_the_refusal() {
    let (mut app, recorder) = selected(vec![device(own_device(), true)]);
    send(
        &mut app,
        ConnMsg::RevokeAsk(client_state::view::Q::new(master(), own_device())),
    );
    send(&mut app, ConnMsg::RevokeConfirm);
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::RevokeDevice {
            master: master(),
            device: own_device(),
        })]
    );
    finish_action(
        &mut app,
        3,
        &Mutation::RevokeDevice {
            master: master(),
            device: own_device(),
        },
        IntentStatus::Failed(precondition(PreconditionView::LastDevice)),
    );
    assert!(
        status(&app).contains("last active device"),
        "{}",
        status(&app)
    );
}

#[test]
fn device_wizard_sends_ttl_and_hides_the_link_until_asked() {
    let (mut app, recorder) = selected(vec![]);
    send(&mut app, ConnMsg::ConnectDevice);
    dev(&mut app, DeviceMsg::Label(String::from("phone")));
    dev(&mut app, DeviceMsg::Ttl(10));
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    assert!(recorder.take().is_empty(), "review comes before sending");
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::CreateInvite {
            master: master(),
            label: String::from("phone"),
            ttl_s: 600,
        })]
    );
    let binding = app.device_submission_binding(IntentId::new(3)).unwrap();
    app.device_created(
        binding,
        NewInvite {
            id: invite_id(),
            expires_at: at(),
            link: secret(LINK),
        },
    );
    assert_eq!(app.layers.device().unwrap().shown_link(), None);
    drop(app.view());
    dev(&mut app, DeviceMsg::Reveal);
    assert_eq!(app.layers.device().unwrap().shown_link(), Some(LINK));
    drop(app.view());
    dev(&mut app, DeviceMsg::Nav(Nav::Esc));
    assert!(app.layers.device().is_none());
}

#[test]
fn consumed_invite_failure_is_explained_and_retry_resends() {
    let (mut app, recorder) = selected(vec![]);
    send(&mut app, ConnMsg::ConnectDevice);
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    assert_eq!(recorder.take().len(), 1);
    finish(
        &mut app,
        3,
        IntentStatus::Failed(precondition(PreconditionView::InviteConsumed)),
    );
    let wizard = app.layers.device().unwrap();
    assert!(matches!(
        wizard.state(),
        Some(crate::form::PhaseState::Failed(
            crate::form::Failure::Retry(_)
        ))
    ));
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    assert_eq!(recorder.take().len(), 1, "retry sends the request again");
}

#[test]
fn revoking_an_invite_sends_it_and_reloads_the_list() {
    let (mut app, recorder) = selected(vec![]);
    let open = InviteInfoView {
        id: invite_id(),
        label: String::from("phone"),
        created_by: client_state::view::Actor::Master,
        expires_at: at(),
        used_at: None,
        used_by: None,
        attempts_left: 5,
    };
    app.connection.detail.as_mut().unwrap().invites = Some(vec![open]);
    drop(app.view());
    send(
        &mut app,
        ConnMsg::RevokeInvite(client_state::view::Q::new(master(), invite_id())),
    );
    assert!(recorder.take().is_empty());
    let owner = app.layers.focus_key().unwrap();
    drop(app.update(Message::Confirm(crate::app::ConfirmMsg::Apply(owner))));
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::RevokeInvite {
            master: master(),
            invite: invite_id(),
        })]
    );
    finish_action(
        &mut app,
        3,
        &Mutation::RevokeInvite {
            master: master(),
            invite: invite_id(),
        },
        IntentStatus::Completed(IntentReply::InviteRevoked(invite_id(), Replayed::No)),
    );
    assert_eq!(
        recorder.take(),
        vec![Intent::Read(ReadRequest::ListInvites(master()))]
    );
}

#[test]
fn remove_with_revoke_revokes_first_and_keeps_the_master_on_failure() {
    let (mut app, recorder) = selected(vec![device(own_device(), true)]);
    send(&mut app, ConnMsg::RemoveAsk(master()));
    drop(app.view());
    send(&mut app, ConnMsg::RemoveRevoke(true));
    send(&mut app, ConnMsg::RemoveConfirm);
    assert_eq!(
        recorder.take(),
        vec![Intent::Mutate(Mutation::RevokeDevice {
            master: master(),
            device: own_device(),
        })]
    );
    assert_eq!(app.connection.removing, Some(master()));
    finish(
        &mut app,
        3,
        IntentStatus::Failed(precondition(PreconditionView::LastDevice)),
    );
    assert_eq!(app.connection.removing, None);
    assert!(status(&app).contains("master was kept"));
    assert!(status(&app).contains("last active device"));
    assert_eq!(app.connection.masters.len(), 1);
}

#[test]
fn revoke_before_remove_needs_a_connection() {
    let (mut app, recorder) = app_with(Some(MasterPhase::Disconnected));
    send(&mut app, ConnMsg::RemoveAsk(master()));
    send(&mut app, ConnMsg::RemoveRevoke(true));
    send(&mut app, ConnMsg::RemoveConfirm);
    assert!(recorder.take().is_empty());
    assert!(status(&app).contains("Connect the master first"));
}

#[test]
fn auto_connect_write_changes_only_that_flag() {
    let registry = MemoryRegistry::new();
    let record = RegistryRecord {
        master_key: KEY,
        label: String::from("Home"),
        endpoints: vec![String::from("wss://host:7000")],
        credential_alias: String::from("alias"),
        device_id: own_device(),
        auto_connect: true,
        state: MasterState::Active,
        added_at: at(),
        last_ready_at: Some(at()),
    };
    registry.upsert_master(&record).unwrap();
    let saved = store::set_auto_connect(&registry, master(), false).unwrap();
    assert!(!saved.auto_connect);
    let stored = registry.masters().unwrap();
    assert_eq!(
        stored,
        vec![RegistryRecord {
            auto_connect: false,
            ..record
        }]
    );
    let unknown = MasterKey::from_bytes([0x99; 32]).master_id();
    let error = store::set_auto_connect(&registry, unknown, true).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalStore);
}

#[test]
fn auto_connect_toggle_shows_the_saved_value_or_reverts() {
    let (mut app, _recorder) = app_with(Some(MasterPhase::Ready));
    send(&mut app, ConnMsg::AutoConnect(master(), false));
    assert!(
        status(&app).contains("Restart hn-code"),
        "no store without a runtime"
    );
    let shown = |app: &App| app.connection.auto_connect_of(&app.connection.masters[0]);
    assert!(shown(&app).on);
    send(&mut app, ConnMsg::AutoConnectSaved(master(), Ok(false)));
    assert!(!shown(&app).on);
    assert!(status(&app).contains("stays offline"));
    send(
        &mut app,
        ConnMsg::AutoConnectSaved(master(), Err(failure("disk full"))),
    );
    assert!(shown(&app).on, "falls back to the loaded value");
    assert!(status(&app).contains("disk full"));
}

#[test]
fn pane_view_builds_in_every_state() {
    let (mut app, _recorder) = app_with(None);
    send(&mut app, ConnMsg::Open);
    drop(app.view());
    send(&mut app, ConnMsg::AddOpen);
    send(&mut app, ConnMsg::InviteText(secret(&uri())));
    drop(app.view());
    for phase in [
        MasterPhase::Ready,
        MasterPhase::Revoked,
        MasterPhase::WrongMaster,
        MasterPhase::PairingRequired,
        MasterPhase::Disconnected,
    ] {
        let (mut app, _recorder) = app_with(Some(phase));
        send(&mut app, ConnMsg::Show(master()));
        drop(app.view());
    }
}

#[test]
fn an_added_master_keeps_pairing_until_it_is_paired() {
    let (mut app, _recorder) = app_with(None);
    app.connection.pairing = Some(master());
    send(&mut app, ConnMsg::Added(Ok(master())));
    assert_eq!(app.connection.pairing, Some(master()));
    assert!(!status(&app).contains("not added"));
    send(&mut app, ConnMsg::Added(Err(failure("store locked"))));
    assert_eq!(app.connection.pairing, None);
    assert!(status(&app).contains("store locked"));
}

#[test]
fn a_removed_master_drops_its_detail_and_saved_toggle() {
    let (mut app, _recorder) = selected(vec![device(own_device(), true)]);
    send(&mut app, ConnMsg::AutoConnectSaved(master(), Ok(false)));
    app.connection.removing = Some(master());
    send(&mut app, ConnMsg::Removed(master(), Ok(())));
    assert_eq!(app.connection.removing, None);
    assert_eq!(app.connection.selected(), None);
    assert!(app.connection.auto_connect.is_empty());
    assert_eq!(status(&app), "Removed Home");
}

#[test]
fn a_failed_removal_keeps_the_master() {
    let (mut app, _recorder) = selected(vec![device(own_device(), true)]);
    app.connection.removing = Some(master());
    send(
        &mut app,
        ConnMsg::Removed(master(), Err(failure("disk full"))),
    );
    assert_eq!(app.connection.removing, None);
    assert_eq!(app.connection.selected(), Some(master()));
    assert!(status(&app).contains("disk full"));
}

#[test]
fn device_review_keeps_values_and_submission_freezes_duplicates() {
    let (mut app, recorder) = selected(vec![]);
    send(&mut app, ConnMsg::ConnectDevice);
    dev(&mut app, DeviceMsg::Label("tablet".into()));
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    assert!(app.layers.device().unwrap().flow.is_last());
    dev(&mut app, DeviceMsg::Nav(Nav::Back));
    let wizard = app.layers.device().unwrap();
    assert_eq!(wizard.flow.current(), 0);
    assert_eq!(
        wizard.values().label,
        "tablet",
        "going back keeps the draft"
    );
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    dev(&mut app, DeviceMsg::Label("changed".into()));
    assert_eq!(recorder.take().len(), 1);
    assert_eq!(app.layers.device().unwrap().values().label, "tablet");
    drop(app.view());
}

#[test]
fn device_wizard_waits_for_the_link_to_be_used() {
    let (mut app, recorder) = selected(vec![
        device(own_device(), true),
        device(other_device(), false),
    ]);
    send(&mut app, ConnMsg::ConnectDevice);
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    recorder.take();
    let binding = app.device_submission_binding(IntentId::new(3)).unwrap();
    app.device_created(
        binding,
        NewInvite {
            id: invite_id(),
            expires_at: at(),
            link: secret(LINK),
        },
    );
    assert!(app.layers.device().unwrap().invite.is_some());
    recorder.take();
    dev(&mut app, DeviceMsg::Poll);
    assert_eq!(recorder.take().len(), 2, "devices and links are re-read");
    let mut used = InviteInfoView {
        id: invite_id(),
        label: String::new(),
        created_by: client_state::view::Actor::Master,
        expires_at: at(),
        used_at: None,
        used_by: None,
        attempts_left: 5,
    };
    finish(
        &mut app,
        5,
        IntentStatus::Completed(IntentReply::Invites(vec![used.clone()])),
    );
    assert!(app.layers.device().unwrap().invite.is_some());
    dev(&mut app, DeviceMsg::Poll);
    recorder.take();
    used.used_at = Some(at());
    used.used_by = Some(other_device());
    finish(
        &mut app,
        7,
        IntentStatus::Completed(IntentReply::Invites(vec![used])),
    );
    assert!(app.layers.device().is_none());
    assert!(app.layers.masters());
    assert_eq!(status(&app), "The new device is connected");
    drop(app.view());
}

#[test]
fn an_invite_for_a_closed_device_flow_cannot_be_revealed_from_its_replacement() {
    let (mut app, _) = selected(vec![]);
    send(&mut app, ConnMsg::ConnectDevice);
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    dev(&mut app, DeviceMsg::Nav(Nav::Primary));
    let binding = app.device_submission_binding(IntentId::new(3)).unwrap();
    assert!(app.layers.close(binding.owner).is_some());
    send(&mut app, ConnMsg::ConnectDevice);
    assert_ne!(app.layers.device_id(), Some(binding.owner));

    app.device_created(
        binding,
        NewInvite {
            id: invite_id(),
            expires_at: at(),
            link: secret(LINK),
        },
    );
    dev(&mut app, DeviceMsg::Reveal);
    let replacement = app.layers.device().unwrap();
    assert!(replacement.invite.is_none());
    assert_eq!(replacement.shown_link(), None);
}
