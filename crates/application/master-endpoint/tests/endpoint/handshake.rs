//! Handshake, bootstrap and pairing negatives (S3-2 §2.4, §7.3, §8.1).

use std::time::Duration;

use catalog::{Actor, RevokeDevice, RevokeOrigin};
use id_base::{DeviceId, InviteId, MasterId};
use protocol::{
    BusyScope, ClientBody, ErrorCode, ErrorDetail, GetMasterInfo, ListProjects, RejectReason,
    ServerBody, UnauthorizedReason, WireCodec,
};
use session_runtime::ActorConfig;
use time_base::Timestamp;

use crate::{
    client::{Boot, Client, device_key, error, hello, invite, pair_body},
    fixture::{Master, bounded},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paired_device_is_granted_block_and_tool_argument_deltas() {
    bounded(async {
        let master = Master::start().await;
        let key = device_key();
        drop(Client::paired_with_key(&master, WireCodec::Postcard, key.clone()).await);
        let client = Client::boot(
            &master,
            key,
            hello(master.runtime.master_id(), WireCodec::Postcard),
        )
        .await
        .welcome();
        let welcome = client.welcome.clone().unwrap();
        for wanted in [
            protocol::Capability::DELTAS,
            protocol::Capability::TOOL_ARGS_DELTAS,
        ] {
            assert!(
                welcome.capabilities.iter().any(|cap| cap.is(wanted)),
                "{wanted} is granted: {:?}",
                welcome.capabilities
            );
        }
        drop(client);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_prologue_master_fails_the_handshake_without_an_app_frame() {
    bounded(async {
        let master = Master::start().await;
        let other = MasterId::from_bytes([7; 32]);
        let client = Client::handshake(&master, device_key(), other, WireCodec::Postcard).await;
        if let Some(mut client) = client {
            // Message 3 failed on the master, which closes without sending anything.
            assert!(client.closes_within(Duration::from_secs(5)).await);
            assert!(client.seen.is_empty());
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn total_connection_cap_applies_to_unpaired_connections() {
    bounded(async {
        let master = Master::start_with(|parts| parts.max_connections = 1).await;
        let first = Client::unpaired(&master, WireCodec::Postcard).await;
        let second = tokio::time::timeout(
            Duration::from_millis(500),
            Client::boot(
                &master,
                device_key(),
                hello(master.runtime.master_id(), WireCodec::Postcard),
            ),
        )
        .await;
        assert!(second.is_err(), "second connection exceeded total cap");
        drop(first);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hello_for_another_master_is_rejected_as_wrong_master() {
    bounded(async {
        let master = Master::start().await;
        let mut wrong = hello(master.runtime.master_id(), WireCodec::Postcard);
        wrong.master_id = MasterId::from_bytes([9; 32]);
        let reject = Client::boot(&master, device_key(), wrong).await.reject();
        assert_eq!(reject.code.reason(), Some(RejectReason::WrongMaster));
        assert_eq!(reject.master_id, Some(master.runtime.master_id()));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn version_and_codec_mismatches_are_rejected_with_what_is_supported() {
    bounded(async {
        let master = Master::start().await;
        let mut old = hello(master.runtime.master_id(), WireCodec::Postcard);
        old.protocol = protocol::ProtocolRange { min: 9, max: 9 };
        let reject = Client::boot(&master, device_key(), old).await.reject();
        assert_eq!(reject.code.reason(), Some(RejectReason::UnsupportedVersion));
        assert_eq!(reject.supported, Some(protocol::ProtocolRange::V10));
        let mut odd = hello(master.runtime.master_id(), WireCodec::Postcard);
        odd.codecs = vec![protocol::CodecName::new("cbor")];
        let reject = Client::boot(&master, device_key(), odd).await.reject();
        assert_eq!(reject.code.reason(), Some(RejectReason::UnsupportedCodec));
        assert_eq!(reject.codecs.map(|codecs| codecs.len()), Some(2));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_device_completes_noise_but_its_hello_is_rejected_unauthorized() {
    bounded(async {
        let master = Master::start().await;
        let key = device_key();
        let client = Client::paired_with_key(&master, WireCodec::Postcard, key.clone()).await;
        drop(client);
        let device = DeviceId::from_static_pub(key.public_key().as_bytes());
        let revoke = RevokeDevice {
            device_id: device,
            by: Actor::Master,
            at: Timestamp::now().unwrap(),
            origin: RevokeOrigin::LocalCli,
        };
        catalog::MasterStore::revoke_device(master.store.as_ref(), revoke, None)
            .await
            .unwrap();
        let reject = Client::boot(
            &master,
            key,
            hello(master.runtime.master_id(), WireCodec::Postcard),
        )
        .await
        .reject();
        assert_eq!(reject.code.reason(), Some(RejectReason::Unauthorized));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paired_welcome_advertises_configured_request_capacities() {
    bounded(async {
        let master = Master::start_with(|parts| {
            parts.max_inflight = 3;
            parts.max_subscriptions = 2;
        })
        .await;
        let client = Client::paired(&master, WireCodec::Postcard).await;
        let limits = client.welcome.as_ref().expect("welcome").limits;
        assert_eq!(limits.max_inflight, 3);
        assert_eq!(limits.max_subscriptions, 2);
        drop(client);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_default_runtime_capacities_are_advertised_in_bootstrap_and_master_info() {
    bounded(async {
        let master = Master::start_with_runtime(|parts| {
            parts.max_executing_sessions = 3;
            parts.process_slots = 5;
            let mut actor = *parts.actor.parts();
            actor.queue_limits.max_items = 7;
            actor.queue_limits.max_bytes = 1234;
            parts.actor = ActorConfig::try_new(actor).expect("actor config");
        })
        .await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let welcome = client.welcome.as_ref().expect("welcome");
        assert_eq!(welcome.limits.max_queue_items, 7);
        let info = match client
            .request(ClientBody::GetMasterInfo(GetMasterInfo {}))
            .await
        {
            ServerBody::MasterInfo(info) => info,
            other => panic!("expected master info, got {other:?}"),
        };
        assert_eq!(info.caps.max_executing_sessions, 3);
        assert_eq!(info.caps.max_processes, 5);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_key_is_welcomed_unpaired_with_only_pair() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::unpaired(&master, WireCodec::Postcard).await;
        let welcome = client.welcome.clone().unwrap();
        assert!(welcome.device.is_none());
        assert_eq!(welcome.capabilities.len(), 1);
        assert!(
            welcome
                .capabilities
                .iter()
                .any(|cap| cap.is(protocol::Capability::PAIR))
        );
        assert_eq!(welcome.limits.max_body, 4_096);
        let refused = error(
            client
                .request(ClientBody::ListProjects(ListProjects {
                    include_archived: protocol::Archived::No,
                }))
                .await,
        );
        assert_eq!(refused.code, ErrorCode::PAIRING_REQUIRED);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unpaired_connections_have_their_own_cap() {
    bounded(async {
        let master = Master::start_with(|parts| parts.max_unpaired = 2).await;
        let key = device_key();
        drop(Client::paired_with_key(&master, WireCodec::Postcard, key.clone()).await);
        let first = Client::unpaired(&master, WireCodec::Postcard).await;
        let second = Client::unpaired(&master, WireCodec::Postcard).await;
        let third = Client::boot(
            &master,
            device_key(),
            hello(master.runtime.master_id(), WireCodec::Postcard),
        )
        .await
        .reject();
        assert_eq!(third.code.reason(), Some(RejectReason::Busy));
        assert!(third.retry_after_ms.is_some());
        // A paired device still gets in: the unpaired cap is separate.
        let paired = Client::boot(
            &master,
            key,
            hello(master.runtime.master_id(), WireCodec::Postcard),
        )
        .await;
        assert!(matches!(paired, Boot::Welcome(_)));
        drop((first, second));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unpaired_connection_is_closed_at_its_deadline() {
    bounded(async {
        let master =
            Master::start_with(|parts| parts.unpaired_deadline = Duration::from_millis(400)).await;
        let mut client = Client::unpaired(&master, WireCodec::Postcard).await;
        assert!(client.closes_within(Duration::from_secs(5)).await);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_rejections_are_uniform_for_unknown_wrong_and_used_invites() {
    bounded(async {
        let master = Master::start().await;
        let (invite_id, code) = invite(&master).await;
        let mut client = Client::unpaired(&master, WireCodec::Postcard).await;
        let unknown = error(
            client
                .request(pair_body(InviteId::from_bytes([3; 16]), code))
                .await,
        );
        let wrong = error(client.request(pair_body(invite_id, [0; 16])).await);
        let paired = Client::paired(&master, WireCodec::Postcard).await;
        drop(paired);
        let mut used_by = Client::unpaired(&master, WireCodec::Postcard).await;
        match used_by.request(pair_body(invite_id, code)).await {
            ServerBody::Paired(_) => {}
            other => panic!("first redemption failed: {other:?}"),
        }
        let used = error(client.request(pair_body(invite_id, code)).await);
        for refused in [&unknown, &wrong, &used] {
            assert_eq!(refused.code, ErrorCode::UNAUTHORIZED);
            assert_eq!(
                refused.detail().unwrap(),
                Some(ErrorDetail::Unauthorized {
                    reason: UnauthorizedReason::PAIRING_REJECTED
                })
            );
            assert_eq!(refused.message, unknown.message);
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_attempts_are_throttled_per_key_and_address() {
    bounded(async {
        let master = Master::start_with(|parts| parts.pairing_attempts = 2).await;
        let mut client = Client::unpaired(&master, WireCodec::Postcard).await;
        let unknown = InviteId::from_bytes([4; 16]);
        for _ in 0..2 {
            let refused = error(client.request(pair_body(unknown, [0; 16])).await);
            assert_eq!(refused.code, ErrorCode::UNAUTHORIZED);
        }
        let throttled = error(client.request(pair_body(unknown, [0; 16])).await);
        assert_eq!(throttled.code, ErrorCode::BUSY);
        assert_eq!(
            throttled.detail().unwrap(),
            Some(ErrorDetail::Busy {
                scope: BusyScope::PAIRING_THROTTLE
            })
        );
        assert!(throttled.retry_after_ms.is_some());
        // The address bucket is empty too, so a new key from it is refused at admission.
        let reject = Client::boot(
            &master,
            device_key(),
            hello(master.runtime.master_id(), WireCodec::Postcard),
        )
        .await
        .reject();
        assert_eq!(reject.code.reason(), Some(RejectReason::Busy));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_upgrades_the_connection_in_place() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        match client
            .request(ClientBody::ListProjects(ListProjects {
                include_archived: protocol::Archived::No,
            }))
            .await
        {
            ServerBody::ProjectList(list) => assert!(list.projects.is_empty()),
            other => panic!("expected a project list, got {other:?}"),
        }
        master.stop().await;
    })
    .await;
}
