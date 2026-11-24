//! Device registry and invites over control RPC (S3-2 §3.2, S3-1 §7.3-§7.4): revoke
//! closes live connections with `Goodbye{revoked}`, the last device is kept, invite
//! codes replay while unused.

use std::time::Duration;

use crypto::NoiseKeyPair;
use id_base::{DeviceId, IdempotencyKey, InviteId};
use protocol::{
    ClientBody, CreateInvite, DeviceUpdated, ErrorDetail, GetMasterInfo, GoodbyeReason, IsSelf,
    ListDevices, ListInvites, NotFoundEntity, PreconditionCurrent, RejectReason, RenameDevice,
    RevokeDevice, RevokeInvite, ServerBody, UnauthorizedReason, WireActor, WireCodec, WireError,
};

use crate::{
    client::{Client, Incoming, device_key, error, hello, pair_body},
    fixture::{Master, bounded},
};

/// How long a revoked connection may take to see its `Goodbye`.
const CLOSE_WITHIN: Duration = Duration::from_secs(5);

fn key() -> IdempotencyKey {
    IdempotencyKey::random().unwrap()
}

pub(crate) fn device_of(key: &NoiseKeyPair) -> DeviceId {
    DeviceId::from_static_pub(key.public_key().as_bytes())
}

fn revoke(device_id: DeviceId, idempotency_key: IdempotencyKey) -> ClientBody {
    ClientBody::RevokeDevice(RevokeDevice {
        device_id,
        idempotency_key,
    })
}

fn updated(body: ServerBody) -> DeviceUpdated {
    match body {
        ServerBody::DeviceUpdated(updated) => updated,
        other => panic!("expected DeviceUpdated, got {other:?}"),
    }
}

fn precondition(error: &WireError) -> Option<PreconditionCurrent> {
    match error.detail().unwrap() {
        Some(ErrorDetail::PreconditionFailed { current }) => {
            PreconditionCurrent::from_open(&current).unwrap()
        }
        other => panic!("expected precondition_failed, got {other:?}"),
    }
}

/// Skips frames until a `Goodbye`, then expects the close.
pub(crate) async fn goodbye_then_close(client: &mut Client) -> GoodbyeReason {
    let until = std::time::Instant::now() + CLOSE_WITHIN;
    let reason = loop {
        match client.next_until(until).await {
            Incoming::Frame(_, ServerBody::Goodbye(goodbye)) => break goodbye.reason,
            Incoming::Frame(..) => {}
            Incoming::Closed => panic!("closed without a goodbye"),
        }
    };
    assert!(
        client.closes_within(CLOSE_WITHIN).await,
        "closed after goodbye"
    );
    reason
}

pub(crate) async fn connect(master: &Master, key: NoiseKeyPair) -> Client {
    Client::boot(
        master,
        key,
        hello(master.runtime.master_id(), WireCodec::Postcard),
    )
    .await
    .welcome()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoking_a_device_closes_all_its_connections_and_its_next_hello_is_rejected() {
    bounded(async {
        let master = Master::start().await;
        let admin_key = device_key();
        let mut admin =
            Client::paired_with_key(&master, WireCodec::Postcard, admin_key.clone()).await;
        let laptop_key = device_key();
        let mut laptop =
            Client::paired_with_key(&master, WireCodec::Json, laptop_key.clone()).await;
        let mut second = connect(&master, laptop_key.clone()).await;
        let laptop_id = device_of(&laptop_key);
        let reply = updated(admin.request(revoke(laptop_id, key())).await);
        assert_eq!(reply.device.device_id, laptop_id);
        assert_eq!(
            reply.device.revoked_by,
            Some(WireActor::Device(device_of(&admin_key)))
        );
        assert!(reply.device.revoked_at_ms.is_some());
        assert_eq!(
            goodbye_then_close(&mut laptop).await,
            GoodbyeReason::REVOKED
        );
        assert_eq!(
            goodbye_then_close(&mut second).await,
            GoodbyeReason::REVOKED
        );
        let reject = Client::boot(
            &master,
            laptop_key,
            hello(master.runtime.master_id(), WireCodec::Postcard),
        )
        .await
        .reject();
        assert_eq!(reject.code.reason(), Some(RejectReason::Unauthorized));
        assert_eq!(reject.message, "revoked");
        // The revoking device's connection is untouched.
        assert!(matches!(
            admin
                .request(ClientBody::GetMasterInfo(GetMasterInfo {}))
                .await,
            ServerBody::MasterInfo(_)
        ));
        drop(admin);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_self_revoke_answers_before_its_goodbye_and_spares_other_devices() {
    bounded(async {
        let master = Master::start().await;
        let mut other = Client::paired(&master, WireCodec::Postcard).await;
        let own_key = device_key();
        let mut own = Client::paired_with_key(&master, WireCodec::Postcard, own_key.clone()).await;
        let own_id = device_of(&own_key);
        let corr = own.send(revoke(own_id, key()), protocol::SubId(0)).await;
        let until = std::time::Instant::now() + CLOSE_WITHIN;
        match own.next_until(until).await {
            Incoming::Frame(header, ServerBody::DeviceUpdated(reply)) => {
                assert_eq!(header.corr, corr);
                assert_eq!(reply.device.this_connection, IsSelf::Yes);
                assert_eq!(reply.device.revoked_by, Some(WireActor::Device(own_id)));
            }
            other => panic!("expected the reply first, got {other:?}"),
        }
        assert_eq!(goodbye_then_close(&mut own).await, GoodbyeReason::REVOKED);
        assert!(matches!(
            other
                .request(ClientBody::GetMasterInfo(GetMasterInfo {}))
                .await,
            ServerBody::MasterInfo(_)
        ));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_device_is_not_revocable_remotely_and_stays_connected() {
    bounded(async {
        let master = Master::start().await;
        let own_key = device_key();
        let mut own = Client::paired_with_key(&master, WireCodec::Postcard, own_key.clone()).await;
        let refused = error(own.request(revoke(device_of(&own_key), key())).await);
        assert_eq!(
            precondition(&refused),
            Some(PreconditionCurrent::LastDevice)
        );
        assert!(matches!(
            own.request(ClientBody::GetMasterInfo(GetMasterInfo {}))
                .await,
            ServerBody::MasterInfo(_)
        ));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoke_device_replays_by_key_and_reports_unknown_devices() {
    bounded(async {
        let master = Master::start().await;
        let mut admin = Client::paired(&master, WireCodec::Postcard).await;
        let other_key = device_key();
        drop(Client::paired_with_key(&master, WireCodec::Postcard, other_key.clone()).await);
        let request_key = key();
        let first = updated(
            admin
                .request(revoke(device_of(&other_key), request_key))
                .await,
        );
        assert_eq!(first.replayed, protocol::Replayed::No);
        let again = updated(
            admin
                .request(revoke(device_of(&other_key), request_key))
                .await,
        );
        assert_eq!(again.replayed, protocol::Replayed::Yes);
        assert_eq!(again.device.revoked_at_ms, first.device.revoked_at_ms);
        let missing = error(
            admin
                .request(revoke(DeviceId::from_bytes([3; 32]), key()))
                .await,
        );
        assert_eq!(
            missing.detail().unwrap(),
            Some(ErrorDetail::NotFound {
                entity: NotFoundEntity::DEVICE
            })
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rename_device_updates_the_listing_replays_and_reports_unknown_devices() {
    bounded(async {
        let master = Master::start().await;
        let own_key = device_key();
        let mut own = Client::paired_with_key(&master, WireCodec::Json, own_key.clone()).await;
        let own_id = device_of(&own_key);
        let request_key = key();
        let rename = |device_id: DeviceId, idempotency_key: IdempotencyKey| {
            ClientBody::RenameDevice(RenameDevice {
                device_id,
                name: String::from("desk"),
                idempotency_key,
            })
        };
        let reply = updated(own.request(rename(own_id, request_key)).await);
        assert_eq!(reply.device.name, "desk");
        assert_eq!(reply.replayed, protocol::Replayed::No);
        let again = updated(own.request(rename(own_id, request_key)).await);
        assert_eq!(again.replayed, protocol::Replayed::Yes);
        let ServerBody::DeviceList(list) =
            own.request(ClientBody::ListDevices(ListDevices {})).await
        else {
            panic!("expected a device list");
        };
        let listed = list
            .devices
            .iter()
            .find(|device| device.device_id == own_id)
            .unwrap();
        assert_eq!(listed.name, "desk");
        assert_eq!(listed.this_connection, IsSelf::Yes);
        let missing = error(
            own.request(rename(DeviceId::from_bytes([5; 32]), key()))
                .await,
        );
        assert_eq!(
            missing.detail().unwrap(),
            Some(ErrorDetail::NotFound {
                entity: NotFoundEntity::DEVICE
            })
        );
        master.stop().await;
    })
    .await;
}

fn create_invite(idempotency_key: IdempotencyKey) -> ClientBody {
    ClientBody::CreateInvite(CreateInvite {
        label: String::from("phone"),
        ttl_s: 600,
        idempotency_key,
    })
}

fn revoke_invite(invite_id: InviteId) -> ClientBody {
    ClientBody::RevokeInvite(RevokeInvite {
        invite_id,
        idempotency_key: key(),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invite_replays_its_code_while_unused_and_is_single_use() {
    bounded(async {
        let master = Master::start().await;
        let mut admin = Client::paired(&master, WireCodec::Postcard).await;
        let invite_key = key();
        let ServerBody::InviteCreated(first) = admin.request(create_invite(invite_key)).await
        else {
            panic!("expected an invite");
        };
        let ServerBody::InviteCreated(again) = admin.request(create_invite(invite_key)).await
        else {
            panic!("expected the replayed invite");
        };
        assert_eq!(again.invite_id, first.invite_id);
        assert_eq!(again.code.expose(), first.code.expose());
        assert_eq!(again.uri, first.uri);
        let ServerBody::InviteList(list) =
            admin.request(ClientBody::ListInvites(ListInvites {})).await
        else {
            panic!("expected an invite list");
        };
        let listed = list
            .invites
            .iter()
            .find(|invite| invite.invite_id == first.invite_id)
            .unwrap();
        assert_eq!(listed.used_by, None);
        assert_eq!(listed.attempts_left, 5);
        // Pairing consumes it; a second pairing and a replay are refused.
        let phone_key = device_key();
        let mut phone = connect(&master, phone_key.clone()).await;
        assert!(matches!(
            phone
                .request(pair_body(first.invite_id, *first.code.expose()))
                .await,
            ServerBody::Paired(_)
        ));
        let mut late = Client::unpaired(&master, WireCodec::Postcard).await;
        let rejected = error(
            late.request(pair_body(first.invite_id, *first.code.expose()))
                .await,
        );
        assert_eq!(
            rejected.detail().unwrap(),
            Some(ErrorDetail::Unauthorized {
                reason: UnauthorizedReason::PAIRING_REJECTED
            })
        );
        let consumed = error(admin.request(create_invite(invite_key)).await);
        assert_eq!(
            precondition(&consumed),
            Some(PreconditionCurrent::InviteConsumed)
        );
        let ServerBody::InviteList(list) =
            admin.request(ClientBody::ListInvites(ListInvites {})).await
        else {
            panic!("expected an invite list");
        };
        let used = list
            .invites
            .iter()
            .find(|invite| invite.invite_id == first.invite_id)
            .unwrap();
        assert_eq!(used.used_by, Some(device_of(&phone_key)));
        assert!(used.used_at_ms.is_some());
        // Revoking a used invite is a no-op success.
        assert!(matches!(
            admin.request(revoke_invite(first.invite_id)).await,
            ServerBody::InviteRevoked(_)
        ));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_invite_cannot_pair_and_an_unknown_one_is_not_found() {
    bounded(async {
        let master = Master::start().await;
        let mut admin = Client::paired(&master, WireCodec::Postcard).await;
        let invite_key = key();
        let ServerBody::InviteCreated(created) = admin.request(create_invite(invite_key)).await
        else {
            panic!("expected an invite");
        };
        let ServerBody::InviteRevoked(revoked) =
            admin.request(revoke_invite(created.invite_id)).await
        else {
            panic!("expected the invite revoked");
        };
        assert_eq!(revoked.invite_id, created.invite_id);
        let mut phone = Client::unpaired(&master, WireCodec::Postcard).await;
        let rejected = error(
            phone
                .request(pair_body(created.invite_id, *created.code.expose()))
                .await,
        );
        assert_eq!(
            rejected.detail().unwrap(),
            Some(ErrorDetail::Unauthorized {
                reason: UnauthorizedReason::PAIRING_REJECTED
            })
        );
        let consumed = error(admin.request(create_invite(invite_key)).await);
        assert_eq!(
            precondition(&consumed),
            Some(PreconditionCurrent::InviteConsumed)
        );
        let missing = error(
            admin
                .request(revoke_invite(InviteId::from_bytes([4; 16])))
                .await,
        );
        assert_eq!(
            missing.detail().unwrap(),
            Some(ErrorDetail::NotFound {
                entity: NotFoundEntity::INVITE
            })
        );
        master.stop().await;
    })
    .await;
}
