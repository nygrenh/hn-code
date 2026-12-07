//! Device registry and invite intents, replies and typed failures.

use hn_code_client_state::view::{
    Actor, Intent, IntentFailure, IntentReply, IntentStatus, MasterPhase, Mutation,
    NotFoundEntity as NotFoundView, PreconditionView, ReadRequest, Replayed, RpcFailureDetail,
};
use id_base::{DeviceId, InviteId};
use protocol::{
    ClientBody, DeviceInfo, DeviceList, DeviceUpdated, ErrorDetail, Goodbye, GoodbyeReason,
    InviteCreated, InviteInfoW, InviteList, InviteRevoked, InviteUri, IsSelf, NotFoundEntity,
    PairingCode, PreconditionCurrent, ServerBody, StaticPub, UnixMillis, WireActor,
};

use crate::common::{Harness, master, paired_device, statuses};
use crate::fixtures::{precondition, request, rpc_error};

const OTHER: DeviceId = DeviceId::from_bytes([8; 32]);
const INVITE: InviteId = InviteId::from_bytes([6; 16]);
const CODE: [u8; 16] = [0x5a; 16];

fn device(id: DeviceId, name: &str, this: IsSelf, revoked: bool) -> DeviceInfo {
    DeviceInfo {
        device_id: id,
        name: name.to_owned(),
        kind: protocol::DeviceKind::new(1),
        paired_at_ms: UnixMillis(10),
        paired_via: Some(INVITE),
        last_seen_ms: UnixMillis(20),
        revoked_at_ms: revoked.then_some(UnixMillis(30)),
        revoked_by: revoked.then_some(WireActor::Device(paired_device().id)),
        this_connection: this,
        ext: Vec::new(),
    }
}

fn mutate(
    harness: &mut Harness,
    mutation: Mutation,
) -> (
    hn_code_client_state::view::IntentId,
    Vec<hn_code_client_state::Effect>,
) {
    harness.intent(Intent::Mutate(mutation))
}

#[test]
fn list_devices_includes_revoked_ones_and_marks_this_device() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::ListDevices(master())));
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::ListDevices(_)));
    let effects = harness.reply(
        corr,
        ServerBody::DeviceList(DeviceList {
            devices: vec![
                device(paired_device().id, "laptop", IsSelf::Yes, false),
                device(OTHER, "phone", IsSelf::No, true),
            ],
        }),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Completed(IntentReply::Devices(devices))] = found.as_slice() else {
        panic!("a device list, got {found:?}");
    };
    assert_eq!(devices.len(), 2);
    assert!(devices[0].this_device);
    assert!(devices[0].revoked_at.is_none());
    assert!(!devices[1].this_device);
    assert!(devices[1].revoked_at.is_some());
    assert_eq!(
        devices[1].revoked_by,
        Some(Actor::Device(paired_device().id))
    );
}

#[test]
fn list_invites_never_carries_a_code() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::ListInvites(master())));
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::ListInvites(_)));
    let effects = harness.reply(
        corr,
        ServerBody::InviteList(InviteList {
            invites: vec![InviteInfoW {
                invite_id: INVITE,
                label: String::from("phone"),
                created_by: WireActor::Master,
                expires_at_ms: UnixMillis(1000),
                used_at_ms: None,
                used_by: None,
                attempts_left: 5,
            }],
        }),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Completed(IntentReply::Invites(invites))] = found.as_slice() else {
        panic!("an invite list, got {found:?}");
    };
    assert_eq!(invites[0].id, INVITE);
    assert_eq!(invites[0].attempts_left, 5);
}

#[test]
fn created_invite_reveals_its_link_but_redacts_it_and_the_code_in_debug() {
    let mut harness = Harness::ready();
    let (id, effects) = mutate(
        &mut harness,
        Mutation::CreateInvite {
            master: master(),
            label: String::from("phone"),
            ttl_s: 300,
        },
    );
    let (corr, body) = request(&effects, |body| matches!(body, ClientBody::CreateInvite(_)));
    let ClientBody::CreateInvite(create) = body else {
        panic!("the matched request")
    };
    assert_eq!(create.ttl_s, 300);
    // Sent once, not queued.
    assert!(harness.state.outbox(master()).is_empty());
    let link = "hn-code://pair?code=5a5a5a5a";
    let effects = harness.reply(
        corr,
        ServerBody::InviteCreated(InviteCreated {
            invite_id: INVITE,
            code: PairingCode::from_bytes(CODE),
            master_id: master(),
            master_static_pub: StaticPub::from_bytes(crate::common::MASTER_KEY),
            endpoints: vec![String::from("ws://127.0.0.1:1")],
            expires_at_ms: UnixMillis(5000),
            uri: InviteUri::new(link),
        }),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Completed(IntentReply::InviteCreated(invite))] = found.as_slice() else {
        panic!("a created invite, got {found:?}");
    };
    assert_eq!(invite.link.reveal(), link);
    assert_eq!(invite.master, master());
    let debug = format!("{effects:?}");
    assert!(!debug.contains("5a5a"), "{debug}");
    assert!(!debug.contains("90, 90"), "{debug}");
}

#[test]
fn create_invite_replay_of_a_consumed_invite_fails_with_invite_consumed() {
    let mut harness = Harness::ready();
    let key = id_base::IdempotencyKey::from_bytes([
        1, 2, 3, 4, 5, 6, 0x40, 8, 0x80, 10, 11, 12, 13, 14, 15, 16,
    ]);
    let (id, effects) = harness.intent(Intent::MutateKeyed {
        mutation: Mutation::CreateInvite {
            master: master(),
            label: String::from("phone"),
            ttl_s: 300,
        },
        key,
    });
    let (corr, body) = request(&effects, |body| matches!(body, ClientBody::CreateInvite(_)));
    let ClientBody::CreateInvite(create) = body else {
        panic!("the matched request")
    };
    assert_eq!(create.idempotency_key, key);
    let effects = harness.reply(corr, precondition(&PreconditionCurrent::InviteConsumed));
    let found = statuses(&effects, id);
    let [IntentStatus::Failed(IntentFailure::Conflict(failure))] = found.as_slice() else {
        panic!("a conflict, got {found:?}");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::Precondition(PreconditionView::InviteConsumed)
    );
}

#[test]
fn revoking_the_last_device_fails_with_a_typed_last_device_precondition() {
    let mut harness = Harness::ready();
    let (id, effects) = mutate(
        &mut harness,
        Mutation::RevokeDevice {
            master: master(),
            device: paired_device().id,
        },
    );
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::RevokeDevice(_)));
    let effects = harness.reply(corr, precondition(&PreconditionCurrent::LastDevice));
    let found = statuses(&effects, id);
    let [IntentStatus::Failed(IntentFailure::Conflict(failure))] = found.as_slice() else {
        panic!("a conflict, got {found:?}");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::Precondition(PreconditionView::LastDevice)
    );
    assert_eq!(
        harness.state.connection(master()).unwrap().phase,
        MasterPhase::Ready
    );
}

#[test]
fn renaming_an_unknown_device_fails_with_not_found_device() {
    let mut harness = Harness::ready();
    let (id, effects) = mutate(
        &mut harness,
        Mutation::RenameDevice {
            master: master(),
            device: OTHER,
            name: String::from("phone"),
        },
    );
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::RenameDevice(_)));
    let effects = harness.reply(
        corr,
        rpc_error(&ErrorDetail::NotFound {
            entity: NotFoundEntity::DEVICE,
        }),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Failed(IntentFailure::Rejected(failure))] = found.as_slice() else {
        panic!("a rejection, got {found:?}");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::NotFound(NotFoundView::Device)
    );
}

#[test]
fn renamed_device_comes_back_through_the_outbox() {
    let mut harness = Harness::ready();
    let (id, effects) = mutate(
        &mut harness,
        Mutation::RenameDevice {
            master: master(),
            device: OTHER,
            name: String::from("desk"),
        },
    );
    assert_eq!(harness.state.outbox(master()).len(), 1);
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::RenameDevice(_)));
    let effects = harness.reply(
        corr,
        ServerBody::DeviceUpdated(DeviceUpdated {
            device: device(OTHER, "desk", IsSelf::No, false),
            replayed: protocol::Replayed::No,
        }),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Completed(IntentReply::Device(device, Replayed::No))] = found.as_slice()
    else {
        panic!("an updated device, got {found:?}");
    };
    assert_eq!(device.name, "desk");
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn revoking_an_invite_returns_its_id() {
    let mut harness = Harness::ready();
    let (id, effects) = mutate(
        &mut harness,
        Mutation::RevokeInvite {
            master: master(),
            invite: INVITE,
        },
    );
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::RevokeInvite(_)));
    let effects = harness.reply(
        corr,
        ServerBody::InviteRevoked(InviteRevoked {
            invite_id: INVITE,
            replayed: protocol::Replayed::Yes,
        }),
    );
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Completed(IntentReply::InviteRevoked(
            INVITE,
            Replayed::Yes
        ))]
    );
}

#[test]
fn self_revoke_answers_first_then_goodbye_revoked_ends_the_master() {
    let mut harness = Harness::ready();
    let (id, effects) = mutate(
        &mut harness,
        Mutation::RevokeDevice {
            master: master(),
            device: paired_device().id,
        },
    );
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::RevokeDevice(_)));
    let effects = harness.reply(
        corr,
        ServerBody::DeviceUpdated(DeviceUpdated {
            device: device(paired_device().id, "laptop", IsSelf::Yes, true),
            replayed: protocol::Replayed::No,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::Device(..))]
    ));
    harness.notice(ServerBody::Goodbye(Goodbye {
        reason: GoodbyeReason::REVOKED,
        message: String::new(),
        retry_after_ms: None,
    }));
    assert_eq!(
        harness.state.connection(master()).unwrap().phase,
        MasterPhase::Revoked
    );
}

#[test]
fn device_reads_while_disconnected_fail_with_not_connected() {
    let mut harness = Harness::new();
    harness.add_master(None);
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::ListDevices(master())));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::NotConnected)]
    );
}
