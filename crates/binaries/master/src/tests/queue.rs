#![allow(
    unused_imports,
    reason = "these queue tests only exercise items from super, not master's prelude"
)]
use crate::prelude::*;

use super::*;

#[::tokio::test]
async fn queue_notifications_evict_full_subscribers_without_waiting() {
    let registry = QueueSubscriberRegistry::default();
    let mut receiver = registry.subscribe();
    let message = Message::QueueSync(protocol::QueueSyncResponse {
        request_id: id_base::Id::new_v4().expect("test request id should be generated"),
        changes: Vec::new(),
        cursor: 1,
        has_more: false,
        snapshot_required: false,
    });

    for _ in 0..QUEUE_SUBSCRIBER_CAPACITY {
        registry.broadcast(message.clone()).await;
    }
    let started = std::time::Instant::now();
    registry.broadcast(message).await;

    assert!(started.elapsed() < Duration::from_millis(100));
    assert!(receiver.recv().await.is_some());
    assert!(registry.subscribers.lock().unwrap().is_empty());
}
#[::tokio::test]
async fn trusted_peer_lists_an_empty_queue() {
    let (endpoint, peer) = queue_test_endpoint().await;
    let request_id = RequestId::new().unwrap().into_uuid();
    let response = endpoint
        .handle_command(
            Command::ListQueue {
                request_id,
                after: None,
                page_items: 10,
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::QueueSnapshot(snapshot) = response.message else {
        panic!("expected queue snapshot: {:?}", response.message);
    };
    assert_eq!(snapshot.request_id, request_id);
    assert!(snapshot.items.is_empty());
    assert_eq!(snapshot.queue_revision, 1);
    assert!(!snapshot.has_more);
}
#[::tokio::test]
async fn trusted_peer_enqueue_message_is_accepted_without_waiting_for_provider() {
    let (endpoint, peer) = queue_test_endpoint().await;
    let session_id = create_test_session(&endpoint, &peer).await;
    let request_id = RequestId::new().unwrap().into_uuid();

    let response = endpoint
        .handle_command(
            Command::EnqueueMessage {
                request_id,
                session_id,
                content: "queued".to_owned(),
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::QueueAccepted(accepted) = response.message else {
        panic!("expected queue accepted response");
    };
    assert_eq!(accepted.request_id, Some(request_id));
    assert!(!accepted.replayed);
    assert_eq!(accepted.item.state, protocol::WireQueueItemState::Queued);

    let replay = endpoint
        .handle_command(
            Command::EnqueueMessage {
                request_id,
                session_id,
                content: "queued".to_owned(),
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::QueueAccepted(replayed) = replay.message else {
        panic!("expected replayed queue accepted response");
    };
    assert!(replayed.replayed);
    assert_eq!(replayed.item.item_id, accepted.item.item_id);
}
#[::tokio::test]
async fn claimed_message_is_completed_by_the_queue_worker() {
    let (endpoint, peer) = queue_test_endpoint().await;
    let session_id = create_test_session(&endpoint, &peer).await;
    endpoint
        .handle_command(
            Command::EnqueueMessage {
                request_id: RequestId::new().unwrap().into_uuid(),
                session_id,
                content: "queued work".to_owned(),
            },
            &peer,
        )
        .await
        .unwrap();
    let now = Timestamp::now_utc();
    let claim = endpoint
        .queue
        .claim_next(
            session::QueueWorkerId::new("test-worker").unwrap(),
            Timestamp::from_unix_timestamp(now.unix_timestamp() + 60).unwrap(),
        )
        .await
        .unwrap()
        .expect("enqueued work must be claimable");
    let (_shutdown_sender, mut shutdown) = ::tokio::sync::watch::channel(false);
    endpoint
        .execute_queue_claim(&claim, &mut shutdown)
        .await
        .unwrap();

    let page = endpoint.queue.list(None, 10).await.unwrap();
    assert_eq!(page.items().len(), 1);
    let item = page
        .items()
        .first()
        .expect("completed queue item must be listed");
    assert_eq!(item.state(), session::QueueItemState::Succeeded);
    assert!(item.terminal_event_sequence().is_some());
}
#[::tokio::test]
async fn queue_worker_failure_stops_the_master() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let queue_repository = service.repository();
    // Hold the worker lease under a different id first, so the master's
    // own queue worker can never acquire it and `run_queue_worker` fails
    // immediately with "another master owns the queue worker".
    let blocker_lease_until =
        Timestamp::from_unix_timestamp(Timestamp::now_utc().unix_timestamp() + 3600).unwrap();
    session::QueueRepository::acquire_worker(
        queue_repository.as_ref(),
        session::QueueWorkerId::new("blocker").unwrap(),
        blocker_lease_until,
    )
    .await
    .unwrap()
    .expect("the blocking worker lease acquisition must succeed");

    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        }),
    )
    .unwrap()
    .with_queue_repository(queue_repository);

    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let (_shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel::<()>();
    let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
        drop(shutdown_receiver.await);
    }));

    let result = ::tokio::time::timeout(FIXTURE_TIMEOUT, server_task)
        .await
        .expect("a dead queue worker must stop the master instead of hanging forever")
        .expect("the server task must not panic");
    assert!(
        result.is_err(),
        "a fatal queue worker failure must surface as a serve_with_shutdown error"
    );

    // The accept loop must have stopped accepting new connections.
    ClientTransport::connect_until(&format!("ws://{address}"), fixture_deadline())
        .await
        .unwrap_err();
}
#[::tokio::test]
async fn queue_worker_reclaims_an_abandoned_lease() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let queue_repository = service.repository();
    // Simulate a master that was killed without releasing its lease: acquire
    // it under a different id with an expiry already in the past, matching
    // what a crashed process leaves behind once its last heartbeat expires.
    let abandoned_lease_until =
        Timestamp::from_unix_timestamp(Timestamp::now_utc().unix_timestamp() - 60).unwrap();
    session::QueueRepository::acquire_worker(
        queue_repository.as_ref(),
        session::QueueWorkerId::new("abandoned").unwrap(),
        abandoned_lease_until,
    )
    .await
    .unwrap()
    .expect("the abandoned worker lease acquisition must succeed");

    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        }),
    )
    .unwrap()
    .with_queue_repository(queue_repository);

    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel::<()>();
    let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
        drop(shutdown_receiver.await);
    }));

    // The master must reclaim the abandoned lease and start accepting
    // connections, instead of failing with "another master owns the queue
    // worker".
    ClientTransport::connect_until(&format!("ws://{address}"), fixture_deadline())
        .await
        .unwrap();

    drop(shutdown_sender);
    ::tokio::time::timeout(FIXTURE_TIMEOUT, server_task)
        .await
        .expect("shutdown must complete")
        .expect("the server task must not panic")
        .expect("a clean shutdown must not surface an error");
}
#[::tokio::test]
async fn queued_message_generation_receives_prior_bounded_history() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let queue_repository = service.repository();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("assistant reply".to_owned()),
        }),
    )
    .unwrap()
    .with_queue_repository(queue_repository);
    let peer = test_peer_identity();
    let session_id = create_test_session(&endpoint, &peer).await;

    for content in ["first request", "second request"] {
        endpoint
            .handle_command(
                Command::EnqueueMessage {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    session_id,
                    content: content.to_owned(),
                },
                &peer,
            )
            .await
            .unwrap();
        let now = Timestamp::now_utc();
        let claim = endpoint
            .queue
            .claim_next(
                session::QueueWorkerId::new(format!("history-{content}")).unwrap(),
                Timestamp::from_unix_timestamp(now.unix_timestamp() + 60).unwrap(),
            )
            .await
            .unwrap()
            .expect("queued message must be claimable");
        let (_shutdown_sender, mut shutdown) = ::tokio::sync::watch::channel(false);
        endpoint
            .execute_queue_claim(&claim, &mut shutdown)
            .await
            .unwrap();
    }

    let calls = calls.lock().unwrap();
    let (_request_id, content, history) = calls.last().unwrap();
    assert_eq!(content, "second request");
    assert_eq!(
        history,
        &vec![
            (ChatRole::User, "first request".to_owned()),
            (ChatRole::Assistant, "assistant reply".to_owned()),
        ]
    );
}
#[::tokio::test]
async fn queue_changes_are_broadcast_to_connected_subscribers() {
    let (endpoint, peer) = queue_test_endpoint().await;
    let session_id = create_test_session(&endpoint, &peer).await;
    let mut subscriber = endpoint.subscribe_queue_changes(&peer).unwrap();

    endpoint
        .handle_command(
            Command::EnqueueMessage {
                request_id: RequestId::new().unwrap().into_uuid(),
                session_id,
                content: "notify collaborators".to_owned(),
            },
            &peer,
        )
        .await
        .unwrap();

    let notification = ::tokio::time::timeout(Duration::from_secs(1), subscriber.recv())
        .await
        .expect("queue notification must be bounded")
        .expect("registered subscriber must remain connected");
    let Message::QueueChanged(change) = notification else {
        panic!("expected unsolicited queue change: {notification:?}");
    };
    assert!(change.request_id.is_none());
    assert_eq!(change.item.state, protocol::WireQueueItemState::Queued);
    assert_eq!(change.sequence, change.item.queue_revision - 1);
}
#[::tokio::test]
async fn authenticated_clients_accept_fifo_work_while_the_head_model_call_is_blocked() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let queue_repository = service.repository();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let started = Arc::new(::tokio::sync::Notify::new());
    let released = Arc::new(AtomicBool::new(false));
    let release = Arc::new(::tokio::sync::Notify::new());
    let provider = GatedRecordingProvider {
        calls: Arc::clone(&calls),
        started: Arc::clone(&started),
        released: Arc::clone(&released),
        release: Arc::clone(&release),
    };
    let endpoint = MasterEndpoint::new(service, Arc::new(provider))
        .unwrap()
        .with_queue_repository(queue_repository);
    let first_peer = test_peer_identity();
    let second_peer = test_peer_identity();
    let session_id = create_test_session(&endpoint, &first_peer).await;
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::watch::channel(false);
    let worker_endpoint = endpoint.clone();
    let worker =
        ::tokio::spawn(async move { worker_endpoint.run_queue_worker(shutdown_receiver).await });

    let first_request = RequestId::new().unwrap();
    let first = endpoint
        .handle_command(
            Command::AppendMessage {
                request_id: first_request.into_uuid(),
                session_id,
                content: "first".to_owned(),
            },
            &first_peer,
        )
        .await
        .unwrap();
    let Message::QueueAccepted(first_accepted) = first.message else {
        panic!("a queued message must acknowledge immediately");
    };
    assert_eq!(
        first_accepted.item.state,
        protocol::WireQueueItemState::Queued
    );
    ::tokio::time::timeout(FIXTURE_TIMEOUT, started.notified())
        .await
        .expect("head queue item should enter the provider within the fixture deadline");

    let second_request = RequestId::new().unwrap();
    let second = endpoint
        .handle_command(
            Command::AppendMessage {
                request_id: second_request.into_uuid(),
                session_id,
                content: "second".to_owned(),
            },
            &second_peer,
        )
        .await
        .unwrap();
    let Message::QueueAccepted(second_accepted) = second.message else {
        panic!("a queued message must acknowledge immediately");
    };
    assert_eq!(
        second_accepted.item.state,
        protocol::WireQueueItemState::Queued
    );
    assert_eq!(
        calls.lock().unwrap().len(),
        1,
        "only the FIFO head may execute"
    );

    released.store(true, Ordering::SeqCst);
    release.notify_waiters();
    let mut finished = false;
    for _ in 0..100 {
        let page = endpoint.queue.list(None, 10).await.unwrap();
        if page.items().len() == 2
            && page
                .items()
                .iter()
                .all(|item| item.state() == session::QueueItemState::Succeeded)
        {
            finished = true;
            break;
        }
        ::tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        finished,
        "both accepted items should complete after releasing the head"
    );
    let observed: Vec<_> = calls
        .lock()
        .unwrap()
        .iter()
        .map(|(_request_id, content, _history)| content.clone())
        .collect();
    assert_eq!(observed, ["first", "second"]);

    shutdown_sender.send(true).unwrap();
    ::tokio::time::timeout(FIXTURE_TIMEOUT, worker)
        .await
        .expect("queue worker should drain within the fixture deadline")
        .unwrap()
        .unwrap();
}
#[::tokio::test]
async fn restart_recovery_keeps_a_possibly_run_execution_unknown_and_idempotent() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let queue_repository = service.repository();
    let endpoint = MasterEndpoint::new(
        service.clone(),
        Arc::new(RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        }),
    )
    .unwrap()
    .with_queue_repository(queue_repository);
    let peer = test_peer_identity();
    let session_id = create_test_session(&endpoint, &peer).await;
    let request_id = RequestId::new().unwrap().into_uuid();
    let command = Command::EnqueueExecute {
        request_id,
        session_id,
        workspace: "workspace".to_owned(),
        revision: "HEAD".to_owned(),
        program: "true".to_owned(),
        arguments: Vec::new(),
        directory: None,
        environment: BTreeMap::new(),
        timeout_ms: 1_000,
        output_limit: 1_024,
    };
    let first = endpoint
        .handle_command(command.clone(), &peer)
        .await
        .unwrap();
    let Message::QueueAccepted(first) = first.message else {
        panic!("queued execution must acknowledge immediately");
    };
    let replay = endpoint.handle_command(command, &peer).await.unwrap();
    let Message::QueueAccepted(replay) = replay.message else {
        panic!("duplicate queued execution must replay its item");
    };
    assert!(replay.replayed);
    assert_eq!(replay.item.item_id, first.item.item_id);
    assert_eq!(
        endpoint.queue.list(None, 10).await.unwrap().items().len(),
        1
    );

    let now = Timestamp::now_utc();
    let claim = endpoint
        .queue
        .claim_next(
            session::QueueWorkerId::new("recovery-test").unwrap(),
            Timestamp::from_unix_timestamp(now.unix_timestamp() + 1).unwrap(),
        )
        .await
        .unwrap()
        .expect("accepted execution must be claimable");
    assert_eq!(claim.item().summary().id().into_uuid(), first.item.item_id);

    // A fresh endpoint models process restart. The expired direct
    // execution is deliberately never handed to a new executor: its
    // external effect may already have happened before the crash.
    let restarted_repository = service.repository();
    let restarted = MasterEndpoint::new(
        service,
        Arc::new(RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        }),
    )
    .unwrap()
    .with_queue_repository(restarted_repository);
    let changes = restarted
        .queue
        .recover_expired_claims(Timestamp::from_unix_timestamp(now.unix_timestamp() + 2).unwrap())
        .await
        .unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        changes
            .first()
            .expect("recovery should report the claimed execution")
            .item()
            .state(),
        session::QueueItemState::Unknown,
        "a possibly-run execution must not be retried after restart"
    );
    assert!(
        restarted
            .queue
            .claim_next(
                session::QueueWorkerId::new("must-not-rerun").unwrap(),
                Timestamp::from_unix_timestamp(now.unix_timestamp() + 60).unwrap(),
            )
            .await
            .unwrap()
            .is_none(),
        "unknown execution is terminal and cannot be claimed again"
    );
}
#[::tokio::test]
async fn trusted_peer_moves_replaces_and_cancels_seeded_queue_items() {
    let (endpoint, peer) = queue_test_endpoint().await;
    let session_id = create_test_session(&endpoint, &peer).await;

    let first = endpoint
        .queue
        .enqueue_message(
            SessionId::from_uuid(session_id),
            RequestId::new().unwrap(),
            id_base::CommandIdentity::from_bytes([1; 32]),
            Timestamp::now_utc(),
            "first",
        )
        .await
        .unwrap();
    let second = endpoint
        .queue
        .enqueue_message(
            SessionId::from_uuid(session_id),
            RequestId::new().unwrap(),
            id_base::CommandIdentity::from_bytes([2; 32]),
            Timestamp::now_utc(),
            "second",
        )
        .await
        .unwrap();

    let response = endpoint
        .handle_command(
            Command::ListQueue {
                request_id: RequestId::new().unwrap().into_uuid(),
                after: None,
                page_items: 10,
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::QueueSnapshot(snapshot) = response.message else {
        panic!("expected queue snapshot: {:?}", response.message);
    };
    assert_eq!(snapshot.items.len(), 2);
    let [first_item, second_item] = <[_; 2]>::try_from(snapshot.items).unwrap();
    assert_eq!(first_item.item_id, first.item().summary().id().into_uuid());
    assert_eq!(
        second_item.item_id,
        second.item().summary().id().into_uuid()
    );

    // Move the second item ahead of the first.
    let move_request_id = RequestId::new().unwrap().into_uuid();
    let response = endpoint
        .handle_command(
            Command::MoveQueueItem {
                request_id: move_request_id,
                item_id: second_item.item_id,
                expected_queue_revision: second_item.queue_revision,
                expected_item_revision: second_item.item_revision,
                position: 1,
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::QueueChanged(moved) = response.message else {
        panic!("expected queue changed: {:?}", response.message);
    };
    assert_eq!(moved.request_id, Some(move_request_id));
    assert_eq!(moved.item.item_id, second_item.item_id);
    assert_eq!(moved.item.position, 1);
    assert_eq!(moved.item.item_revision, second_item.item_revision + 1);
    assert!(moved.item.queue_revision > second_item.queue_revision);

    // Replace the first item's payload.
    let response = endpoint
        .handle_command(
            Command::ReplaceQueueItem {
                request_id: RequestId::new().unwrap().into_uuid(),
                item_id: first_item.item_id,
                expected_queue_revision: moved.item.queue_revision,
                expected_item_revision: first_item.item_revision,
                payload: protocol::WireQueueItemPayload::Message {
                    content: "replaced".to_owned(),
                },
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::QueueChanged(replaced) = response.message else {
        panic!("expected queue changed: {:?}", response.message);
    };
    assert_eq!(replaced.item.item_id, first_item.item_id);
    assert_eq!(replaced.item.state, protocol::WireQueueItemState::Queued);
    assert_eq!(replaced.item.item_revision, first_item.item_revision + 1);

    // Cancel the replaced item.
    let response = endpoint
        .handle_command(
            Command::CancelQueueItem {
                request_id: RequestId::new().unwrap().into_uuid(),
                item_id: first_item.item_id,
                expected_queue_revision: replaced.item.queue_revision,
                expected_item_revision: replaced.item.item_revision,
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::QueueChanged(cancelled) = response.message else {
        panic!("expected queue changed: {:?}", response.message);
    };
    assert_eq!(
        cancelled.item.state,
        protocol::WireQueueItemState::Cancelled
    );
}
#[::tokio::test]
async fn queue_edit_rejects_a_stale_revision_over_the_wire() {
    let (endpoint, peer) = queue_test_endpoint().await;
    let session_id = create_test_session(&endpoint, &peer).await;
    let enqueued = endpoint
        .queue
        .enqueue_message(
            SessionId::from_uuid(session_id),
            RequestId::new().unwrap(),
            id_base::CommandIdentity::from_bytes([3; 32]),
            Timestamp::now_utc(),
            "hello",
        )
        .await
        .unwrap();
    let summary = enqueued.item().summary();
    let item_id = summary.id().into_uuid();
    let stale_queue_revision = summary.queue_revision().value();
    let stale_item_revision = summary.item_revision().value();

    // The first move succeeds and advances both revisions.
    endpoint
        .handle_command(
            Command::MoveQueueItem {
                request_id: RequestId::new().unwrap().into_uuid(),
                item_id,
                expected_queue_revision: stale_queue_revision,
                expected_item_revision: stale_item_revision,
                position: 5,
            },
            &peer,
        )
        .await
        .unwrap();

    // Retrying against the now-stale revisions is rejected.
    let error = endpoint
        .handle_command(
            Command::CancelQueueItem {
                request_id: RequestId::new().unwrap().into_uuid(),
                item_id,
                expected_queue_revision: stale_queue_revision,
                expected_item_revision: stale_item_revision,
            },
            &peer,
        )
        .await
        .unwrap_err();
    assert_eq!(wire_error(&error).code, WireErrorCode::Conflict);
}
/// End-to-end smoke test: a real master (real transport, real queue
/// worker loop) driven by two independent client connections over the
/// wire protocol, editing the same queue concurrently.
#[::tokio::test]
async fn concurrent_clients_edit_the_queue_while_the_real_worker_drains_it() {
    fn enqueue_frame(session_id: id_base::Id, content: &str) -> Frame {
        Frame::new(Message::Command(Command::EnqueueMessage {
            request_id: RequestId::new().unwrap().into_uuid(),
            session_id,
            content: content.to_owned(),
        }))
    }

    fn list_queue_frame() -> Frame {
        Frame::new(Message::Command(Command::ListQueue {
            request_id: RequestId::new().unwrap().into_uuid(),
            after: None,
            page_items: 10,
        }))
    }

    fn queue_item(
        snapshot: &protocol::QueueSnapshotResponse,
        item_id: id_base::Id,
    ) -> protocol::WireQueueItemSummary {
        snapshot
            .items
            .iter()
            .find(|item| item.item_id == item_id)
            .cloned()
            .expect("queue snapshot must contain the requested item")
    }

    let service = open_master("sqlite::memory:").await.unwrap();
    let queue_repository = service.repository();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let started = Arc::new(::tokio::sync::Notify::new());
    let released = Arc::new(AtomicBool::new(false));
    let release = Arc::new(::tokio::sync::Notify::new());
    let provider = GatedRecordingProvider {
        calls: Arc::clone(&calls),
        started: Arc::clone(&started),
        released: Arc::clone(&released),
        release: Arc::clone(&release),
    };
    let endpoint = MasterEndpoint::new(service, Arc::new(provider))
        .unwrap()
        .with_queue_repository(queue_repository);

    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
    // `serve_with_shutdown` spawns the real queue worker loop and accepts
    // real client connections, unlike calling `claim_next`/
    // `execute_queue_claim` directly at the service layer.
    let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
        drop(shutdown_receiver.await);
    }));

    let deadline = fixture_deadline();
    let (mut client_a, mut channel_a, codec_a) = connect_test_client_until(address, deadline).await;
    let (mut client_b, mut channel_b, codec_b) = connect_test_client_until(address, deadline).await;

    // Client A creates the session both clients enqueue work against.
    let created = roundtrip_skipping_notifications(
        &mut client_a,
        &mut channel_a,
        &codec_a,
        &Frame::new(Message::Command(Command::CreateSession {
            request_id: RequestId::new().unwrap().into_uuid(),
        })),
        deadline,
    )
    .await;
    let Message::CommandEvent(created) = created.message else {
        panic!(
            "expected correlated create-session event: {:?}",
            created.message
        );
    };
    let session_id = created.session_id;

    // Interleave enqueues from both clients rather than batching one
    // client's edits before the other's.
    let accepted_alpha = roundtrip_skipping_notifications(
        &mut client_a,
        &mut channel_a,
        &codec_a,
        &enqueue_frame(session_id, "alpha"),
        deadline,
    )
    .await;
    let accepted_bravo = roundtrip_skipping_notifications(
        &mut client_b,
        &mut channel_b,
        &codec_b,
        &enqueue_frame(session_id, "bravo"),
        deadline,
    )
    .await;
    let accepted_charlie = roundtrip_skipping_notifications(
        &mut client_a,
        &mut channel_a,
        &codec_a,
        &enqueue_frame(session_id, "charlie"),
        deadline,
    )
    .await;
    let accepted_delta = roundtrip_skipping_notifications(
        &mut client_b,
        &mut channel_b,
        &codec_b,
        &enqueue_frame(session_id, "delta"),
        deadline,
    )
    .await;
    let Message::QueueAccepted(bravo) = accepted_bravo.message else {
        panic!("expected queue accepted: {:?}", accepted_bravo.message);
    };
    let Message::QueueAccepted(charlie) = accepted_charlie.message else {
        panic!("expected queue accepted: {:?}", accepted_charlie.message);
    };
    let Message::QueueAccepted(delta) = accepted_delta.message else {
        panic!("expected queue accepted: {:?}", accepted_delta.message);
    };
    let _ = accepted_alpha;
    let bravo_id = bravo.item.item_id;
    let charlie_id = charlie.item.item_id;
    let delta_id = delta.item.item_id;

    // The real worker loop has already claimed "alpha" (the FIFO head)
    // and is blocked in the gated provider; the remaining three items
    // are still queued and safe to edit concurrently.
    ::tokio::time::timeout(FIXTURE_TIMEOUT, started.notified())
        .await
        .expect("the real worker loop should claim the queue head");

    let snapshot_response = roundtrip_skipping_notifications(
        &mut client_a,
        &mut channel_a,
        &codec_a,
        &list_queue_frame(),
        deadline,
    )
    .await;
    let Message::QueueSnapshot(snapshot) = snapshot_response.message else {
        panic!("expected queue snapshot: {:?}", snapshot_response.message);
    };
    let mut queue_revision = snapshot.queue_revision;
    let bravo_item = queue_item(&snapshot, bravo_id);
    let charlie_item = queue_item(&snapshot, charlie_id);
    let delta_item = queue_item(&snapshot, delta_id);

    // Client B reorders "delta" ahead of "bravo".
    let moved = roundtrip_skipping_notifications(
        &mut client_b,
        &mut channel_b,
        &codec_b,
        &Frame::new(Message::Command(Command::MoveQueueItemRelative {
            request_id: RequestId::new().unwrap().into_uuid(),
            item_id: delta_id,
            expected_queue_revision: queue_revision,
            expected_item_revision: delta_item.item_revision,
            anchor: protocol::WireQueueMoveAnchor::Before { item_id: bravo_id },
        })),
        deadline,
    )
    .await;
    let Message::QueueChanged(moved) = moved.message else {
        panic!("expected queue changed: {:?}", moved.message);
    };
    assert_eq!(moved.item.item_id, delta_id);
    queue_revision = moved.item.queue_revision;

    // Client A cancels "bravo".
    let cancelled = roundtrip_skipping_notifications(
        &mut client_a,
        &mut channel_a,
        &codec_a,
        &Frame::new(Message::Command(Command::CancelQueueItem {
            request_id: RequestId::new().unwrap().into_uuid(),
            item_id: bravo_id,
            expected_queue_revision: queue_revision,
            expected_item_revision: bravo_item.item_revision,
        })),
        deadline,
    )
    .await;
    let Message::QueueChanged(cancelled) = cancelled.message else {
        panic!("expected queue changed: {:?}", cancelled.message);
    };
    assert_eq!(
        cancelled.item.state,
        protocol::WireQueueItemState::Cancelled
    );
    assert!(cancelled.item.terminal_event_sequence.is_none());
    queue_revision = cancelled.item.queue_revision;

    // Client B replaces "charlie"'s payload.
    let replaced = roundtrip_skipping_notifications(
        &mut client_b,
        &mut channel_b,
        &codec_b,
        &Frame::new(Message::Command(Command::ReplaceQueueItem {
            request_id: RequestId::new().unwrap().into_uuid(),
            item_id: charlie_id,
            expected_queue_revision: queue_revision,
            expected_item_revision: charlie_item.item_revision,
            payload: protocol::WireQueueItemPayload::Message {
                content: "charlie-replaced".to_owned(),
            },
        })),
        deadline,
    )
    .await;
    let Message::QueueChanged(replaced) = replaced.message else {
        panic!("expected queue changed: {:?}", replaced.message);
    };
    assert_eq!(replaced.item.state, protocol::WireQueueItemState::Queued);

    // Release the gated provider: the worker can now drain "alpha", then
    // "delta", then the replaced "charlie" one at a time; "bravo" must
    // never execute.
    released.store(true, Ordering::SeqCst);
    release.notify_waiters();

    let final_snapshot = ::tokio::time::timeout(FIXTURE_TIMEOUT, async {
        loop {
            let response = roundtrip_skipping_notifications(
                &mut client_a,
                &mut channel_a,
                &codec_a,
                &list_queue_frame(),
                deadline,
            )
            .await;
            let Message::QueueSnapshot(snapshot) = response.message else {
                panic!("expected queue snapshot: {:?}", response.message);
            };
            let running = snapshot
                .items
                .iter()
                .filter(|item| item.state == protocol::WireQueueItemState::Running)
                .count();
            assert!(
                running <= 1,
                "the single worker must never run two items at once"
            );
            let all_terminal = snapshot.items.iter().all(|item| {
                matches!(
                    item.state,
                    protocol::WireQueueItemState::Succeeded
                        | protocol::WireQueueItemState::Failed
                        | protocol::WireQueueItemState::Cancelled
                )
            });
            if all_terminal {
                break snapshot;
            }
            ::tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the real worker loop should drain the queue to terminal states");

    assert_eq!(final_snapshot.items.len(), 4);
    for item in &final_snapshot.items {
        let expected_state = if item.item_id == bravo_id {
            protocol::WireQueueItemState::Cancelled
        } else {
            protocol::WireQueueItemState::Succeeded
        };
        assert_eq!(
            item.state, expected_state,
            "unexpected terminal state for item {:?}",
            item.item_id
        );
    }

    // The real worker executed items strictly one at a time, in FIFO
    // order as edited: the original head "alpha", then the reordered
    // "delta", then the replaced "charlie"; the cancelled "bravo" never
    // reached the provider.
    let recorded_content: Vec<String> = calls
        .lock()
        .unwrap()
        .iter()
        .map(|(_request_id, content, _history)| content.clone())
        .collect();
    assert_eq!(
        recorded_content,
        vec![
            "alpha".to_owned(),
            "delta".to_owned(),
            "charlie-replaced".to_owned(),
        ]
    );

    client_a.close_until(deadline).await.unwrap();
    client_b.close_until(deadline).await.unwrap();
    shutdown_sender.send(()).unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn resume_queue_round_trips_committed_changes() {
    let (endpoint, peer) = queue_test_endpoint().await;
    let session_id = create_test_session(&endpoint, &peer).await;
    endpoint
        .queue
        .enqueue_message(
            SessionId::from_uuid(session_id),
            RequestId::new().unwrap(),
            id_base::CommandIdentity::from_bytes([4; 32]),
            Timestamp::now_utc(),
            "hello",
        )
        .await
        .unwrap();

    let response = endpoint
        .handle_resume_queue(ResumeQueueRequest {
            request_id: RequestId::new().unwrap().into_uuid(),
            after: 0,
            page_items: 10,
        })
        .await
        .unwrap();
    let Message::QueueSync(sync) = response.message else {
        panic!("expected queue sync: {:?}", response.message);
    };
    assert_eq!(sync.changes.len(), 1);
    assert!(!sync.snapshot_required);
    assert!(!sync.has_more);
    assert_eq!(sync.cursor, sync.changes.first().unwrap().sequence);

    let next_cursor = sync.cursor;
    let response = endpoint
        .handle_resume_queue(ResumeQueueRequest {
            request_id: RequestId::new().unwrap().into_uuid(),
            after: next_cursor,
            page_items: 10,
        })
        .await
        .unwrap();
    let Message::QueueSync(sync) = response.message else {
        panic!("expected queue sync: {:?}", response.message);
    };
    assert!(sync.changes.is_empty());
    assert_eq!(sync.cursor, next_cursor);
    assert!(!sync.snapshot_required);
}
#[::tokio::test]
async fn legacy_control_commands_are_admitted_to_the_queue() {
    let (endpoint, peer) = queue_test_endpoint().await;
    let session_id = create_test_session(&endpoint, &peer).await;
    let request_id = RequestId::new().unwrap().into_uuid();
    let response = endpoint
        .handle_command(
            Command::CreateCheckpoint {
                request_id,
                session_id,
                label: "queued checkpoint".to_owned(),
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::QueueAccepted(accepted) = response.message else {
        panic!("expected queue acceptance: {:?}", response.message);
    };
    assert_eq!(accepted.request_id, Some(request_id));
    assert_eq!(
        accepted.item.kind,
        protocol::WireQueueItemKind::CreateCheckpoint
    );
    assert_eq!(accepted.item.state, protocol::WireQueueItemState::Queued);
    let events = endpoint
        .service
        .events(SessionId::from_uuid(session_id))
        .await
        .unwrap();
    assert_eq!(events.len(), 1, "admission must not append session events");
}
#[::tokio::test]
async fn untrusted_peer_is_rejected_for_all_queue_commands() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let queue_repository = service.repository();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let root = std::env::temp_dir().join(format!(
        "tau-master-queue-security-{}",
        id_base::Id::new_v4().unwrap()
    ));
    let key_store: Arc<dyn KeyStore> = Arc::new(FileKeyStore::new(&root));
    let endpoint = MasterEndpoint::with_key_store(
        service,
        Some(Arc::new(provider)),
        key_store,
        "master",
        None,
    )
    .unwrap()
    .with_queue_repository(queue_repository);
    let peer = test_peer_identity();

    let commands = [
        Command::EnqueueMessage {
            request_id: RequestId::new().unwrap().into_uuid(),
            session_id: id_base::Id::new_v4().unwrap(),
            content: "hi".to_owned(),
        },
        Command::EnqueueExecute {
            request_id: RequestId::new().unwrap().into_uuid(),
            session_id: id_base::Id::new_v4().unwrap(),
            workspace: "workspace".to_owned(),
            revision: "HEAD".to_owned(),
            program: "true".to_owned(),
            arguments: Vec::new(),
            directory: None,
            environment: BTreeMap::new(),
            timeout_ms: 1,
            output_limit: 1,
        },
        Command::ListQueue {
            request_id: RequestId::new().unwrap().into_uuid(),
            after: None,
            page_items: 10,
        },
        Command::MoveQueueItem {
            request_id: RequestId::new().unwrap().into_uuid(),
            item_id: id_base::Id::new_v4().unwrap(),
            expected_queue_revision: 1,
            expected_item_revision: 1,
            position: 1,
        },
        Command::ReplaceQueueItem {
            request_id: RequestId::new().unwrap().into_uuid(),
            item_id: id_base::Id::new_v4().unwrap(),
            expected_queue_revision: 1,
            expected_item_revision: 1,
            payload: protocol::WireQueueItemPayload::Message {
                content: "hi".to_owned(),
            },
        },
        Command::CancelQueueItem {
            request_id: RequestId::new().unwrap().into_uuid(),
            item_id: id_base::Id::new_v4().unwrap(),
            expected_queue_revision: 1,
            expected_item_revision: 1,
        },
        Command::ResumeQueue(ResumeQueueRequest {
            request_id: RequestId::new().unwrap().into_uuid(),
            after: 0,
            page_items: 10,
        }),
    ];
    for command in commands {
        let error = endpoint.handle_command(command, &peer).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Pairing);
    }
    drop(std::fs::remove_dir_all(root));
}
