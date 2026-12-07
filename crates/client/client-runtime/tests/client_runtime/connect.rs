//! Connecting, pinning, reconnecting and per-connection limits.

use hn_code_client_runtime::re_exports::ClientRegistry;
use hn_code_client_runtime::re_exports::view::{
    ClientEvent, Intent, IntentFailure, IntentStatus, MasterPhase, Mutation,
};
use hn_code_client_runtime::{MasterKey, RuntimeEvent};
use protocol::{ClientBody, FeedCursor};

use crate::common::{
    Fixture, assert_holds, bounded, config, deadline, phase, retry_window, wait_event, wait_for,
    wait_ready,
};
use crate::fake::{FEED_CURSOR, FakeMaster, Options, Seen};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paired_master_answers_hello_with_welcome_and_reaches_ready() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, _events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_ready(&mut handle, fake.id()).await;
        fake.expect(|seen| matches!(seen, Seen::Hello).then_some(()))
            .await;
        fake.expect(|seen| match seen {
            Seen::Frame {
                body: ClientBody::SubscribeSessionList(_),
                ..
            } => Some(()),
            _ => None,
        })
        .await;
        let snapshot = wait_for(&mut handle, |snapshot| {
            snapshot
                .master(fake.id())
                .is_some_and(|master| master.session_list().loaded)
        })
        .await;
        let connection = snapshot.connection(fake.id()).unwrap();
        assert_eq!(connection.master_name.as_deref(), Some("fake"));
        assert!(connection.device.is_some());
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_pinned_key_stops_connecting_before_the_device_key_is_sent() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        // Pins a key the fake does not hold.
        let wrong = MasterKey::from_bytes(
            *crypto::generate_noise_keypair()
                .unwrap()
                .public_key()
                .as_bytes(),
        );
        fixture
            .registry
            .upsert_master(&crate::common::record(
                wrong,
                "impostor",
                vec![fake.url()],
                true,
            ))
            .unwrap();
        let (runtime, mut events) = fixture.start(config()).await;
        let master = wait_event(&mut events, |event| match event {
            RuntimeEvent::WrongMasterKey { master } => Some(master),
            _ => None,
        })
        .await;
        assert_eq!(master, wrong.master_id());
        let mut handle = runtime.handle();
        wait_for(&mut handle, |snapshot| {
            phase(snapshot, wrong.master_id()) == Some(MasterPhase::Disconnected)
        })
        .await;
        fake.expect(|seen| matches!(seen, Seen::HandshakeAborted).then_some(()))
            .await;
        // A retry would leave Disconnected before dialling.
        assert_holds(
            &mut handle,
            |snapshot| phase(snapshot, wrong.master_id()) == Some(MasterPhase::Disconnected),
            retry_window(),
            "no retry is scheduled",
        )
        .await;
        let later = fake.drain();
        assert!(
            !later
                .iter()
                .any(|seen| matches!(seen, Seen::Accepted | Seen::Hello)),
            "no retry and no hello: {later:?}"
        );
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnects_after_the_master_closes_and_resumes_the_session_list_from_its_cursor() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, _events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_for(&mut handle, |snapshot| {
            snapshot
                .master(fake.id())
                .is_some_and(|master| master.session_list().loaded)
        })
        .await;
        let first = fake
            .expect(|seen| match seen {
                Seen::Frame {
                    body: ClientBody::SubscribeSessionList(subscribe),
                    ..
                } => Some(subscribe.from),
                _ => None,
            })
            .await;
        assert_eq!(first, None, "the first subscription asks for a snapshot");
        fake.close_all();
        fake.expect(|seen| matches!(seen, Seen::Closed).then_some(()))
            .await;
        let resumed = fake
            .expect(|seen| match seen {
                Seen::Frame {
                    body: ClientBody::SubscribeSessionList(subscribe),
                    ..
                } => Some(subscribe.from),
                _ => None,
            })
            .await;
        assert_eq!(resumed, Some(FeedCursor { seq: FEED_CURSOR }));
        wait_ready(&mut handle, fake.id()).await;
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_master_dropping_leaves_the_other_connected() {
    bounded(async {
        let first = FakeMaster::start(Options::default()).await;
        let mut second = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&first);
        fixture.paired_with(&second);
        let (runtime, _events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_ready(&mut handle, first.id()).await;
        wait_ready(&mut handle, second.id()).await;
        second.drain();
        first.stop();
        wait_for(&mut handle, |snapshot| {
            phase(snapshot, first.id()) != Some(MasterPhase::Ready)
        })
        .await;
        // The drop is handled once a retry of the first is scheduled.
        wait_for(&mut handle, |snapshot| {
            matches!(
                phase(snapshot, first.id()),
                Some(MasterPhase::Backoff { .. })
            )
        })
        .await;
        // Covers the first master's retries, each of which fails.
        assert_holds(
            &mut handle,
            |snapshot| phase(snapshot, second.id()) == Some(MasterPhase::Ready),
            retry_window(),
            "the second master stays ready",
        )
        .await;
        assert!(
            !second
                .drain()
                .iter()
                .any(|seen| matches!(seen, Seen::Closed | Seen::Accepted)),
            "the second connection was not touched"
        );
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversize_frame_reports_encode_failed_and_is_never_sent() {
    bounded(async {
        let mut fake = FakeMaster::start(Options {
            max_body: 512,
            ..Options::default()
        })
        .await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, mut events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_ready(&mut handle, fake.id()).await;
        let intent = handle
            .intent(Intent::Mutate(Mutation::RegisterProject {
                master: fake.id(),
                name: String::from("big"),
                repo_path: format!("/{}", "a".repeat(2000)),
                default_branch: None,
            }))
            .unwrap();
        let status = wait_event(&mut events, |event| match event {
            RuntimeEvent::Client(ClientEvent::Intent { id, status, .. })
                if id == intent && !matches!(status, IntentStatus::Queued) =>
            {
                Some(status)
            }
            _ => None,
        })
        .await;
        assert_eq!(status, IntentStatus::Failed(IntentFailure::TooLarge));
        assert!(
            !fake.drain().iter().any(|seen| matches!(
                seen,
                Seen::Frame {
                    body: ClientBody::RegisterProject(_),
                    ..
                } | Seen::Closed
            )),
            "nothing oversize was sent and the connection stayed up"
        );
        assert_eq!(
            phase(&handle.snapshot(), fake.id()),
            Some(MasterPhase::Ready)
        );
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}
