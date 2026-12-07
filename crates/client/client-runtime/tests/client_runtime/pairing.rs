//! Pairing with an invite, persisting the credential, and reconnecting as paired.

use hn_code_client_runtime::re_exports::ClientRegistry;
use hn_code_client_runtime::re_exports::view::{
    ClientEvent, DeviceKind, PairingSecret, PairingTicket,
};
use hn_code_client_runtime::{ErrorKind, Invite, KeyStoreCredentials, RuntimeEvent};
use id_base::InviteId;
use key_store::KeyStore;
use protocol::ClientBody;

use crate::common::{Fixture, bounded, config, deadline, wait_event, wait_ready};
use crate::fake::{FakeMaster, Options, Seen};

const INVITE: InviteId = InviteId::from_bytes([5; 16]);
const CODE: [u8; 16] = [0xab; 16];

fn invite(fake: &FakeMaster) -> Invite {
    Invite {
        master_key: fake.key(),
        label: String::from("fake"),
        endpoints: vec![fake.url()],
        ticket: PairingTicket {
            invite_id: INVITE,
            code: PairingSecret::from_bytes(CODE),
            device_name: String::from("laptop"),
            device_kind: DeviceKind::Cli,
        },
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invite_pairs_persists_the_credential_and_reconnects_as_paired() {
    bounded(async {
        let mut fake = FakeMaster::start(Options {
            invite: Some((INVITE, CODE)),
            ..Options::default()
        })
        .await;
        let fixture = Fixture::new();
        let (runtime, mut events) = fixture.start(config()).await;
        let handle = runtime.handle();
        let master = handle.add_master(invite(&fake)).await.unwrap();
        assert_eq!(master, fake.id());
        wait_event(&mut events, |event| match event {
            RuntimeEvent::Client(ClientEvent::Paired { master: paired, .. }) => {
                (paired == master).then_some(())
            }
            _ => None,
        })
        .await;
        wait_event(&mut events, |event| match event {
            RuntimeEvent::CredentialSaved { master: saved } => (saved == master).then_some(()),
            _ => None,
        })
        .await;
        fake.expect(|seen| match seen {
            Seen::Frame {
                body: ClientBody::Pair(_),
                ..
            } => Some(()),
            _ => None,
        })
        .await;
        let stored = fixture
            .keys
            .get_device_credential(&KeyStoreCredentials::alias(master))
            .unwrap();
        assert_eq!(stored.master_static_key(), fake.key().as_bytes());
        assert_eq!(fixture.registry.masters().unwrap().len(), 1);

        runtime.shutdown(deadline()).await.unwrap();
        fake.drain();

        // A new run loads the stored credential and is welcomed as paired.
        let (runtime, _events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_ready(&mut handle, master).await;
        let device = handle.snapshot().connection(master).unwrap().device.clone();
        assert_eq!(device.unwrap().name, "laptop");
        let seen = fake.drain();
        assert!(
            !seen.iter().any(|seen| matches!(
                seen,
                Seen::Frame {
                    body: ClientBody::Pair(_),
                    ..
                }
            )),
            "no second pairing: {seen:?}"
        );
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_an_unknown_master_fails_and_removing_a_known_one_forgets_it() {
    bounded(async {
        let fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, _events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_ready(&mut handle, fake.id()).await;
        let unknown = hn_code_client_runtime::MasterKey::from_bytes([3; 32]).master_id();
        let error = handle.remove_master(unknown).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnknownMaster);
        handle.remove_master(fake.id()).await.unwrap();
        crate::common::wait_for(&mut handle, |snapshot| {
            snapshot.connection(fake.id()).is_none()
        })
        .await;
        runtime.shutdown(deadline()).await.unwrap();
        // The forget job ran before shutdown returned.
        assert!(fixture.registry.masters().unwrap().is_empty());
        let error = fixture
            .keys
            .get_device_credential(&KeyStoreCredentials::alias(fake.id()))
            .unwrap_err();
        assert_eq!(error.kind(), key_store::ErrorKind::NotFound);
    })
    .await;
}

/// A paired master whose stored endpoint is stale, as after a master restart.
fn stale_fixture(fake: &FakeMaster) -> Fixture {
    let fixture = Fixture::new();
    fixture.paired_with(fake);
    let mut stale = fixture.registry.masters().unwrap().remove(0);
    stale.endpoints = vec![String::from("ws://127.0.0.1:1")];
    stale.label = String::from("old label");
    fixture.registry.upsert_master(&stale).unwrap();
    fixture
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn re_pairing_a_known_master_updates_its_endpoint_and_credential() {
    bounded(async {
        let fake = FakeMaster::start(Options {
            invite: Some((INVITE, CODE)),
            ..Options::default()
        })
        .await;
        let fixture = stale_fixture(&fake);
        let alias = KeyStoreCredentials::alias(fake.id());
        let old = fixture.keys.get_device_credential(&alias).unwrap();
        let (runtime, mut events) = fixture.start(config()).await;
        let handle = runtime.handle();
        let master = handle.add_master(invite(&fake)).await.unwrap();
        assert_eq!(master, fake.id());
        wait_event(&mut events, |event| match event {
            RuntimeEvent::CredentialSaved { master: saved } => (saved == master).then_some(()),
            _ => None,
        })
        .await;
        runtime.shutdown(deadline()).await.unwrap();
        let records = fixture.registry.masters().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].endpoints, vec![fake.url()]);
        assert_eq!(records[0].label, "fake");
        let new = fixture.keys.get_device_credential(&alias).unwrap();
        assert_ne!(
            new.device_keypair().public_key().as_bytes(),
            old.device_keypair().public_key().as_bytes()
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_re_pairing_keeps_the_stored_entry() {
    bounded(async {
        let mut fake = FakeMaster::start(Options {
            invite: Some((INVITE, CODE)),
            ..Options::default()
        })
        .await;
        let fixture = stale_fixture(&fake);
        let (runtime, _events) = fixture.start(config()).await;
        let handle = runtime.handle();
        let mut wrong = invite(&fake);
        wrong.ticket.code = PairingSecret::from_bytes([0; 16]);
        handle.add_master(wrong).await.unwrap();
        // The master ignores a wrong code; wait until it saw the attempt.
        fake.expect(|seen| match seen {
            Seen::Frame {
                body: ClientBody::Pair(_),
                ..
            } => Some(()),
            _ => None,
        })
        .await;
        runtime.shutdown(deadline()).await.unwrap();
        let records = fixture.registry.masters().unwrap();
        assert_eq!(records[0].endpoints, vec![String::from("ws://127.0.0.1:1")]);
        assert_eq!(records[0].label, "old label");
    })
    .await;
}
