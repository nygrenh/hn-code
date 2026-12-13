//! Event backpressure, shutdown and configuration bounds.

use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use hn_code_client_runtime::re_exports::view::{ClientEvent, Intent, IntentFailure, IntentStatus};
use hn_code_client_runtime::{
    ClientRuntime, ErrorKind, MasterKey, MemoryRegistry, RuntimeConfig, RuntimeEvent,
};
use protocol::ClientBody;

use crate::common::{Fixture, bounded, config, deadline, wait_event, wait_ready};
use crate::fake::{FakeMaster, Options, Seen};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_consumer_gets_resync_and_never_blocks_the_runtime() {
    bounded(async {
        let fixture = Fixture::new();
        let (runtime, mut slow) = fixture
            .start(RuntimeConfig {
                event_capacity: 4,
                ..config()
            })
            .await;
        let handle = runtime.handle();
        let unknown = MasterKey::from_bytes([3; 32]).master_id();
        let ids: Vec<_> = (0..20)
            .map(|_| handle.intent(Intent::Connect(unknown)).unwrap())
            .collect();
        let last = *ids.last().unwrap();
        // Commands run in order, so the probe's event follows all twenty.
        let mut probe = handle.events();
        let probe_id = handle.intent(Intent::Connect(unknown)).unwrap();
        wait_event(&mut probe, |event| match event {
            RuntimeEvent::Client(ClientEvent::Intent { id, .. }) => (id == probe_id).then_some(()),
            _ => None,
        })
        .await;

        let first = slow.next().await.unwrap();
        let RuntimeEvent::Resync { missed } = first else {
            panic!("the slow reader is told it lagged: {first:?}");
        };
        assert!(missed >= 16, "missed {missed}");
        // After the resync marker, the newest events are still delivered in order.
        let mut seen_last = false;
        while let Some(event) = slow.try_next() {
            if let RuntimeEvent::Client(ClientEvent::Intent { id, status, .. }) = event {
                assert_eq!(status, IntentStatus::Failed(IntentFailure::UnknownMaster));
                seen_last |= id == last;
            }
        }
        assert!(seen_last);
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_says_goodbye_and_joins_every_task() {
    bounded(async {
        let mut fake = FakeMaster::start(Options::default()).await;
        let fixture = Fixture::new();
        fixture.paired_with(&fake);
        let (runtime, mut events) = fixture.start(config()).await;
        let mut handle = runtime.handle();
        wait_ready(&mut handle, fake.id()).await;
        runtime.shutdown(deadline()).await.unwrap();
        fake.expect(|seen| match seen {
            Seen::Frame {
                body: ClientBody::Goodbye(_),
                ..
            } => Some(()),
            _ => None,
        })
        .await;
        fake.expect(|seen| matches!(seen, Seen::Closed).then_some(()))
            .await;
        let error = handle.intent(Intent::Connect(fake.id())).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ShuttingDown);
        // Snapshots published during shutdown are still readable, then the watch ends.
        let error = loop {
            if let Err(error) = handle.changed().await {
                break error;
            }
        };
        assert_eq!(error.kind(), ErrorKind::ShuttingDown);
        // Streams end once the owner is gone.
        while events.next().await.is_some() {}
        assert!(handle.events().next().await.is_none());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn snapshot_after_commands_is_bounded_and_stops_with_owner() {
    bounded(async {
        let fixture = Fixture::new();
        let (runtime, _events) = fixture.start(config()).await;
        let handle = runtime.handle();
        let before = handle.snapshot();
        let unknown = MasterKey::from_bytes([7; 32]).master_id();
        handle
            .intent(hn_code_client_runtime::re_exports::view::Intent::Connect(
                unknown,
            ))
            .unwrap();
        assert_eq!(handle.snapshot().version(), before.version());
        let after = handle.snapshot_after_commands(deadline()).await.unwrap();
        assert!(after.version() > before.version());

        let expired = std::time::Instant::now();
        let error = handle.snapshot_after_commands(expired).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Timeout);

        runtime.shutdown(deadline()).await.unwrap();
        let error = handle
            .snapshot_after_commands(deadline())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ShuttingDown);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_snapshot_probe_after_enqueue_is_harmless() {
    bounded(async {
        let fixture = Fixture::new();
        let (runtime, _events) = fixture.start(config()).await;
        let handle = runtime.handle();
        let mut context = Context::from_waker(Waker::noop());
        let mut probe = Box::pin(handle.snapshot_after_commands(deadline()));
        assert!(matches!(
            Future::poll(probe.as_mut(), &mut context),
            Poll::Pending
        ));
        drop(probe);

        let _snapshot = handle.snapshot_after_commands(deadline()).await.unwrap();
        runtime.shutdown(deadline()).await.unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn zero_capacities_are_rejected_before_anything_starts() {
    bounded(async {
        let fixture = Fixture::new();
        let keys: Arc<dyn key_store::KeyStore> = fixture.keys.clone();
        let error = ClientRuntime::start(
            RuntimeConfig {
                event_capacity: 0,
                ..config()
            },
            keys,
            hn_code_client_runtime::RuntimeStores {
                registry: Some(Arc::new(MemoryRegistry::new())),
                ..hn_code_client_runtime::RuntimeStores::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.kind(),
            ErrorKind::Invalid {
                field: "event_capacity"
            }
        );
    })
    .await;
}
