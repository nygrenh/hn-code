#![allow(
    unused_imports,
    reason = "these streaming tests only exercise items from super, not master's prelude"
)]
use crate::prelude::*;

use super::*;

#[::tokio::test]
async fn streaming_loopback_delivers_ordered_chunks_then_terminal_response() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let request_id = RequestId::new().unwrap();
    let provider = StreamingProvider {
        deltas: vec!["Hel".to_owned(), "lo, ".to_owned(), "world".to_owned()],
        final_usage: Some(agent::ChatUsage {
            prompt_tokens: 3,
            completion_tokens: 5,
            total_tokens: 8,
        }),
        hang_at_end: false,
        stream_calls: Arc::new(Mutex::new(0)),
    };

    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;

    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "hi"),
        deadline,
    )
    .await;

    let mut chunks = Vec::new();
    let response = loop {
        let frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
        match frame.message {
            Message::ChatResponseChunk(chunk) => {
                assert_eq!(chunk.request_id, request_id.into_uuid());
                assert_eq!(chunk.session_id, session_id.into_uuid());
                chunks.push(chunk);
            }
            Message::ChatResponse(response) => break response,
            other => panic!("unexpected message while streaming: {other:?}"),
        }
    };

    // The fixture also yields a trailing empty-text usage delta; it must
    // not produce a fourth chunk on the wire.
    assert_eq!(chunks.len(), 3);
    assert_eq!(
        chunks
            .iter()
            .map(|chunk| chunk.sequence)
            .collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    let concatenated: String = chunks.iter().map(|chunk| chunk.delta.clone()).collect();
    assert_eq!(concatenated, "Hello, world");
    assert_eq!(response.content, "Hello, world");
    assert_eq!(response.request_id, request_id.into_uuid());
    assert_eq!(response.session_id, session_id.into_uuid());

    let events = verification_service.events(session_id).await.unwrap();
    let assistant = events
        .iter()
        .find_map(|event| match event.payload() {
            event_log::EventPayload::AssistantResponse(assistant) => Some(assistant),
            _ => None,
        })
        .expect("assistant response event is durable");
    assert_eq!(assistant.content(), "Hello, world");

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn streaming_durable_replay_sends_zero_chunks() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let request_id = RequestId::new().unwrap();
    let stream_calls = Arc::new(Mutex::new(0));
    let provider = StreamingProvider {
        deltas: vec!["only".to_owned(), " once".to_owned()],
        final_usage: None,
        hang_at_end: false,
        stream_calls: Arc::clone(&stream_calls),
    };

    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;

    // First round: drains the stream and commits durably.
    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "hi"),
        deadline,
    )
    .await;
    let first_response = loop {
        let frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
        match frame.message {
            Message::ChatResponseChunk(_) => {}
            Message::ChatResponse(response) => break response,
            other => panic!("unexpected message while streaming: {other:?}"),
        }
    };
    assert_eq!(first_response.content, "only once");
    assert_eq!(*stream_calls.lock().unwrap(), 1);

    // Second round: the exact same request_id/content must replay the
    // durable response as one frame, with zero chunks and no second
    // provider stream call.
    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "hi"),
        deadline,
    )
    .await;
    let replay_frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
    let Message::ChatResponse(replay_response) = replay_frame.message else {
        panic!("expected a single non-streamed chat response on replay");
    };
    assert_eq!(replay_response.content, "only once");
    assert_eq!(replay_response.user_event, first_response.user_event);
    assert_eq!(*stream_calls.lock().unwrap(), 1);

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn streaming_timeout_mid_stream_sends_error_and_does_not_persist() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let request_id = RequestId::new().unwrap();
    let provider = StreamingProvider {
        deltas: vec!["partial".to_owned(), " text".to_owned()],
        final_usage: None,
        hang_at_end: true,
        stream_calls: Arc::new(Mutex::new(0)),
    };
    let config = MasterConfig::new(4)
        .unwrap()
        .with_model_timeout(Duration::from_millis(80))
        .unwrap();

    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider))
        .unwrap()
        .with_config(config);
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;

    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "hi"),
        deadline,
    )
    .await;

    let mut chunks = Vec::new();
    let error = loop {
        let frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
        match frame.message {
            Message::ChatResponseChunk(chunk) => chunks.push(chunk),
            Message::Error { error, .. } => break error,
            other => panic!("unexpected message while streaming: {other:?}"),
        }
    };
    assert_eq!(chunks.len(), 2);
    assert_eq!(error.code, WireErrorCode::Internal);

    assert!(
        verification_service
            .assistant_response(session_id, request_id)
            .await
            .unwrap()
            .is_none(),
        "a timed-out generation must not be durably committed"
    );

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn streaming_response_over_limit_is_rejected_without_persistence() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let request_id = RequestId::new().unwrap();
    let provider = StreamingProvider {
        deltas: vec!["x".repeat(protocol::MAX_CHAT_CHUNK_DELTA_BYTES + 1)],
        final_usage: None,
        hang_at_end: false,
        stream_calls: Arc::new(Mutex::new(0)),
    };

    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;

    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "hi"),
        deadline,
    )
    .await;

    let Message::Error { error, .. } =
        recv_frame_until(&mut transport, &mut channel, &codec, deadline)
            .await
            .message
    else {
        panic!("expected resource-limit response");
    };
    assert_eq!(error.code, WireErrorCode::ResourceLimit);
    assert!(
        verification_service
            .assistant_response(session_id, request_id)
            .await
            .unwrap()
            .is_none(),
        "an oversized stream must not be durably committed"
    );

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn streaming_terminal_response_over_secure_limit_is_not_persisted() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let request_id = RequestId::new().unwrap();
    let provider = StreamingProvider {
        deltas: vec!["x".repeat(protocol::MAX_CHAT_CHUNK_DELTA_BYTES); 5],
        final_usage: None,
        hang_at_end: false,
        stream_calls: Arc::new(Mutex::new(0)),
    };
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;

    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "hi"),
        deadline,
    )
    .await;

    let mut chunks = 0;
    let error = loop {
        let frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
        match frame.message {
            Message::ChatResponseChunk(_) => chunks += 1,
            Message::Error { error, .. } => break error,
            other => panic!("unexpected message while streaming: {other:?}"),
        }
    };
    assert_eq!(chunks, 5);
    assert_eq!(error.code, WireErrorCode::ResourceLimit);
    assert!(
        verification_service
            .assistant_response(session_id, request_id)
            .await
            .unwrap()
            .is_none(),
        "a stream whose terminal frame exceeds Noise must not be durable"
    );

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn streaming_client_disconnect_mid_stream_still_commits_durably() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let request_id = RequestId::new().unwrap();
    let provider = StreamingProvider {
        deltas: vec!["one".to_owned(), "two".to_owned(), "three".to_owned()],
        final_usage: None,
        hang_at_end: false,
        stream_calls: Arc::new(Mutex::new(0)),
    };

    let first_server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let first_address = first_server.local_addr().unwrap();
    let first_endpoint = MasterEndpoint::new(service.clone(), Arc::new(provider)).unwrap();
    let first_task = ::tokio::spawn(first_endpoint.serve_once(first_server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) =
        connect_test_client_until(first_address, deadline).await;

    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "hi"),
        deadline,
    )
    .await;

    // Read exactly one chunk, then drop the connection mid-stream. The
    // master must keep draining the provider and commit the durable
    // response anyway; the terminal frame send will simply fail on the
    // now-dead connection, which the existing connection loop already
    // tolerates as an ordinary disconnect.
    let first_frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
    assert!(matches!(first_frame.message, Message::ChatResponseChunk(_)));
    drop(transport);
    // The first server task will end (its final frame send fails on the
    // dropped connection); tolerate whatever it returns and just wait
    // for it to finish so persistence has had a chance to complete.
    match join_fixture(first_task, deadline).await {
        Ok(_) | Err(_) => {}
    }

    // Reconnect with a fresh client and a provider that must not be
    // called: the durable response should already be committed.
    let calls = Arc::new(Mutex::new(Vec::new()));
    let second_provider = RecordingProvider {
        calls: Arc::clone(&calls),
        result: ProviderResult::Success("must-not-be-used".to_owned()),
    };
    let second_server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let second_address = second_server.local_addr().unwrap();
    let second_endpoint = MasterEndpoint::new(service.clone(), Arc::new(second_provider)).unwrap();
    let second_task = ::tokio::spawn(second_endpoint.serve_once(second_server));
    let deadline = fixture_deadline();
    let (mut second_transport, mut second_channel, second_codec) =
        connect_test_client_until(second_address, deadline).await;

    let replay = roundtrip_until(
        &mut second_transport,
        &mut second_channel,
        &second_codec,
        &append_frame(request_id, session_id, "hi"),
        deadline,
    )
    .await;
    let Message::ChatResponse(replay_response) = replay.message else {
        panic!("expected the durable response to replay as one frame");
    };
    assert_eq!(replay_response.content, "onetwothree");
    assert!(
        calls.lock().unwrap().is_empty(),
        "reconnecting must not re-invoke the provider once the response is durable"
    );

    let events = service.events(session_id).await.unwrap();
    let assistant = events
        .iter()
        .find_map(|event| match event.payload() {
            event_log::EventPayload::AssistantResponse(assistant) => Some(assistant),
            _ => None,
        })
        .expect("assistant response event is durable");
    assert_eq!(assistant.content(), "onetwothree");

    second_transport.close_until(deadline).await.unwrap();
    join_fixture(second_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn later_turns_receive_prior_turns_as_ordered_history() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = RecordingProvider {
        calls: Arc::clone(&calls),
        result: ProviderResult::Success("reply".to_owned()),
    };
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let peer = test_peer_identity();

    for content in ["first", "second", "third"] {
        endpoint
            .handle_command(
                Command::AppendMessage {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    session_id: session_id.into_uuid(),
                    content: content.to_owned(),
                },
                &peer,
            )
            .await
            .unwrap();
    }

    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    let [first_call, second_call, third_call] = calls.as_slice() else {
        panic!("expected exactly three recorded calls");
    };
    assert_eq!(first_call.2, Vec::new());
    assert_eq!(
        second_call.2,
        vec![
            (ChatRole::User, "first".to_owned()),
            (ChatRole::Assistant, "reply".to_owned())
        ]
    );
    assert_eq!(
        third_call.2,
        vec![
            (ChatRole::User, "first".to_owned()),
            (ChatRole::Assistant, "reply".to_owned()),
            (ChatRole::User, "second".to_owned()),
            (ChatRole::Assistant, "reply".to_owned()),
        ]
    );
}
#[::tokio::test]
async fn history_is_bounded_to_the_recent_event_window() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = RecordingProvider {
        calls: Arc::clone(&calls),
        result: ProviderResult::Success("reply".to_owned()),
    };
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let peer = test_peer_identity();

    for round in 0..25 {
        endpoint
            .handle_command(
                Command::AppendMessage {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    session_id: session_id.into_uuid(),
                    content: format!("turn {round}"),
                },
                &peer,
            )
            .await
            .unwrap();
    }

    let calls = calls.lock().unwrap();
    let last_history = &calls.last().unwrap().2;
    assert!(last_history.len() <= HISTORY_WINDOW_EVENTS);
    assert!(!last_history.contains(&(ChatRole::User, "turn 0".to_owned())));
    assert!(last_history.contains(&(ChatRole::User, "turn 23".to_owned())));
}
#[cfg(target_os = "linux")]
#[::tokio::test]
async fn execution_persistence_failure_reservation_prevents_rerun() {
    let root = std::env::temp_dir().join(format!(
        "tau-execution-reservation-{}",
        id_base::Id::new_v4().unwrap()
    ));
    let repository = root.join("repository");
    let worktrees = root.join("worktrees");
    ::tokio::fs::create_dir_all(&repository).await.unwrap();
    git_fixture(&repository, &["init", "-b", "main"]).await;
    git_fixture(
        &repository,
        &["config", "user.email", "tau@example.invalid"],
    )
    .await;
    git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
    ::tokio::fs::write(repository.join("README"), b"fixture")
        .await
        .unwrap();
    git_fixture(&repository, &["add", "README"]).await;
    git_fixture(&repository, &["commit", "-m", "fixture"]).await;

    let session_id = SessionId::new().unwrap();
    let inner = session_sqlite::SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let service = MasterService::new(FailNextAssistantRepository {
        inner,
        fail_next: Arc::new(AtomicBool::new(false)),
        fail_next_execution: Arc::new(AtomicBool::new(true)),
    });
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".into()),
        }),
    )
    .unwrap()
    .with_approval_policy(Arc::new(agent::AutoApprove))
    .with_local_execution("main", repository, worktrees, root.join("blobs"), 1)
    .unwrap();
    let counter = root.join("invocations");
    let request_id = RequestId::new().unwrap();
    let command = Command::Execute {
        request_id: request_id.into_uuid(),
        session_id: session_id.into_uuid(),
        workspace: "main".into(),
        revision: "HEAD".into(),
        program: "/bin/sh".into(),
        arguments: vec!["-c".into(), format!("printf x >> {}", counter.display())],
        directory: None,
        environment: std::collections::BTreeMap::new(),
        timeout_ms: 5_000,
        output_limit: 1024,
    };
    let peer = test_peer_identity();
    let error = endpoint
        .handle_command(command.clone(), &peer)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Service);
    assert_eq!(::tokio::fs::read(&counter).await.unwrap(), b"x");

    let retry = endpoint.handle_command(command, &peer).await.unwrap_err();
    assert_eq!(retry.kind(), ErrorKind::Service);
    assert!(retry.message().contains("outcome is uncertain"));
    assert_eq!(::tokio::fs::read(&counter).await.unwrap(), b"x");
    std::fs::remove_dir_all(root).unwrap();
}
#[cfg(target_os = "linux")]
#[::tokio::test]
async fn local_execution_persists_artifacts_replays_and_retains_worktree() {
    async fn git(root: &std::path::Path, arguments: &[&str]) {
        git_fixture(root, arguments).await;
    }

    let root = std::env::temp_dir().join(format!(
        "tau-execute-e2e-{}",
        id_base::Id::new_v4().unwrap()
    ));
    let repository = root.join("repository");
    let worktrees = root.join("worktrees");
    let blobs = root.join("blobs");
    ::tokio::fs::create_dir_all(&repository).await.unwrap();
    git(&repository, &["init", "-b", "main"]).await;
    git(
        &repository,
        &["config", "user.email", "tau@example.invalid"],
    )
    .await;
    git(&repository, &["config", "user.name", "Tau Test"]).await;
    ::tokio::fs::write(repository.join("README"), b"fixture")
        .await
        .unwrap();
    git(&repository, &["add", "README"]).await;
    git(&repository, &["commit", "-m", "fixture"]).await;

    let session_id = SessionId::new().unwrap();
    let database_url = format!("sqlite://{}?mode=rwc", root.join("session.db").display());
    let service = open_master(&database_url).await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let endpoint = MasterEndpoint::new(
        service.clone(),
        Arc::new(RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".into()),
        }),
    )
    .unwrap()
    .with_approval_policy(Arc::new(agent::AutoApprove))
    .with_local_execution(
        "main",
        repository.clone(),
        worktrees.clone(),
        blobs.clone(),
        2,
    )
    .unwrap();
    let peer = test_peer_identity();
    let reserved_request = RequestId::new().unwrap();
    service
        .create_checkpoint_command(
            session_id,
            reserved_request,
            Command::CreateCheckpoint {
                request_id: reserved_request.into_uuid(),
                session_id: session_id.into_uuid(),
                label: "reserved".into(),
            }
            .identity(),
            Timestamp::now_utc(),
            "reserved",
        )
        .await
        .unwrap();
    let preflight_error = endpoint
        .handle_command(
            Command::Execute {
                request_id: reserved_request.into_uuid(),
                session_id: session_id.into_uuid(),
                workspace: "main".into(),
                revision: "HEAD".into(),
                program: "/usr/bin/printf".into(),
                arguments: vec!["must-not-run".into()],
                directory: None,
                environment: std::collections::BTreeMap::new(),
                timeout_ms: 5_000,
                output_limit: 1024,
            },
            &peer,
        )
        .await
        .unwrap_err();
    assert_eq!(preflight_error.kind(), ErrorKind::Service);
    assert!(
        !::tokio::fs::try_exists(worktrees.join(reserved_request.into_uuid().to_string()))
            .await
            .unwrap()
    );
    let request_id = RequestId::new().unwrap();
    let command = Command::Execute {
        request_id: request_id.into_uuid(),
        session_id: session_id.into_uuid(),
        workspace: "main".into(),
        revision: "HEAD".into(),
        program: "/usr/bin/printf".into(),
        arguments: vec!["tau-output".into()],
        directory: None,
        environment: std::collections::BTreeMap::new(),
        timeout_ms: 5_000,
        output_limit: 1024,
    };
    let first = endpoint
        .handle_command(command.clone(), &peer)
        .await
        .unwrap();
    let Message::ExecutionResponse(first) = first.message else {
        panic!("expected execution response");
    };
    let digest = first.stdout_artifact.expect("stdout artifact");
    let digest_text: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        ::tokio::fs::read(blobs.join(digest_text)).await.unwrap(),
        b"tau-output"
    );
    assert!(
        ::tokio::fs::try_exists(
            worktrees
                .join("main")
                .join(format!("session-{}", session_id.into_uuid()))
        )
        .await
        .unwrap()
    );

    drop(endpoint);
    drop(service);
    let replay_service = open_master(&database_url).await.unwrap();
    let replay_endpoint = MasterEndpoint::new(
        replay_service.clone(),
        Arc::new(RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".into()),
        }),
    )
    .unwrap()
    .with_approval_policy(Arc::new(agent::AutoApprove))
    .with_local_execution("main", repository, worktrees, blobs, 2)
    .unwrap();
    let replay = replay_endpoint
        .handle_command(command, &peer)
        .await
        .unwrap();
    let Message::ExecutionResponse(replay) = replay.message else {
        panic!("expected replay response");
    };
    assert_eq!(replay.event.sequence, first.event.sequence);
    let conflict = replay_endpoint
        .handle_command(
            Command::Execute {
                request_id: request_id.into_uuid(),
                session_id: session_id.into_uuid(),
                workspace: "main".into(),
                revision: "HEAD".into(),
                program: "/usr/bin/false".into(),
                arguments: Vec::new(),
                directory: None,
                environment: std::collections::BTreeMap::new(),
                timeout_ms: 5_000,
                output_limit: 1024,
            },
            &peer,
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.kind(), ErrorKind::Service);
    let timeout_request = RequestId::new().unwrap();
    let timeout = replay_endpoint
        .handle_command(
            Command::Execute {
                request_id: timeout_request.into_uuid(),
                session_id: session_id.into_uuid(),
                workspace: "main".into(),
                revision: "HEAD".into(),
                program: "/usr/bin/sleep".into(),
                arguments: vec!["2".into()],
                directory: None,
                environment: std::collections::BTreeMap::new(),
                timeout_ms: 30,
                output_limit: 1024,
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::ExecutionResponse(timeout) = timeout.message else {
        panic!("expected timeout response");
    };
    assert_eq!(timeout.outcome, protocol::ExecutionOutcome::TimedOut);
    assert!(
        ::tokio::fs::try_exists(
            replay_endpoint
                .execution
                .as_ref()
                .unwrap()
                .worktree_root
                .join("main")
                .join(format!("session-{}", session_id.into_uuid()))
        )
        .await
        .unwrap()
    );
    assert_eq!(replay_service.events(session_id).await.unwrap().len(), 4);
    drop(replay_endpoint);
    drop(replay_service);
    std::fs::remove_dir_all(root).unwrap();
}
#[cfg(target_os = "linux")]
#[::tokio::test]
async fn direct_execution_cancellation_drains_descendants_and_retains_worktree() {
    let root = std::env::temp_dir().join(format!(
        "tau-direct-cancellation-e2e-{}",
        id_base::Id::new_v4().unwrap()
    ));
    let repository = root.join("repository");
    let worktrees = root.join("worktrees");
    let blobs = root.join("blobs");
    let pid_file = root.join("descendant.pid");
    ::tokio::fs::create_dir_all(&repository).await.unwrap();
    git_fixture(&repository, &["init", "-b", "main"]).await;
    git_fixture(
        &repository,
        &["config", "user.email", "tau@example.invalid"],
    )
    .await;
    git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
    ::tokio::fs::write(repository.join("README"), b"fixture")
        .await
        .unwrap();
    git_fixture(&repository, &["add", "README"]).await;
    git_fixture(&repository, &["commit", "-m", "fixture"]).await;

    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        }),
    )
    .unwrap()
    .with_config(
        MasterConfig::new(1)
            .unwrap()
            .with_shutdown_timeout(Duration::from_nanos(1))
            .unwrap(),
    )
    .with_approval_policy(Arc::new(agent::AutoApprove))
    .with_local_execution("main", repository, worktrees.clone(), blobs, 1)
    .unwrap();
    let request_id = RequestId::new().unwrap();
    let command = Command::Execute {
        request_id: request_id.into_uuid(),
        session_id: session_id.into_uuid(),
        workspace: "main".to_owned(),
        revision: "HEAD".to_owned(),
        program: "/bin/sh".to_owned(),
        arguments: vec![
            "-c".to_owned(),
            format!(
                "echo saved > first-retained; sleep 300 & echo $! > {} ; wait",
                pid_file.display()
            ),
        ],
        directory: None,
        environment: BTreeMap::new(),
        timeout_ms: 120_000,
        output_limit: 1024,
    };
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
    let server_task = ::tokio::spawn(endpoint.clone().serve_with_shutdown(server, async move {
        drop(shutdown_receiver.await);
    }));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;
    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &Frame::new(Message::Command(command)),
        deadline,
    )
    .await;
    ::tokio::time::timeout(Duration::from_secs(2), async {
        while !::tokio::fs::try_exists(&pid_file).await.unwrap() {
            ::tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("direct execution fixture should record its descendant");
    shutdown_sender.send(()).unwrap();
    let shutdown_error = join_fixture(server_task, deadline)
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(shutdown_error.kind(), ErrorKind::Lifecycle);
    ::tokio::time::timeout(Duration::from_secs(2), async {
        while endpoint
            .execution
            .as_ref()
            .unwrap()
            .active_execution_cancellations
            .lock()
            .unwrap()
            .contains_key(&format!(
                "execution/{}/{}",
                session_id.into_uuid(),
                request_id.into_uuid()
            ))
        {
            ::tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed-out shutdown must drain execution through supervision");
    let pid = ::tokio::fs::read_to_string(&pid_file)
        .await
        .unwrap()
        .trim()
        .parse::<u32>()
        .unwrap();
    if let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        assert_eq!(status.split_whitespace().nth(2), Some("Z"));
    }
    assert!(
        ::tokio::fs::try_exists(
            worktrees
                .join("main")
                .join(format!("session-{}", session_id.into_uuid()))
        )
        .await
        .unwrap()
    );
    drop(transport);

    let abrupt_request = RequestId::new().unwrap();
    let abrupt_pid_file = root.join("abrupt-descendant.pid");
    let abrupt_command = Command::Execute {
        request_id: abrupt_request.into_uuid(),
        session_id: session_id.into_uuid(),
        workspace: "main".to_owned(),
        revision: "HEAD".to_owned(),
        program: "/bin/sh".to_owned(),
        arguments: vec![
            "-c".to_owned(),
            format!(
                "echo saved > second-retained; sleep 300 & echo $! > {} ; wait",
                abrupt_pid_file.display()
            ),
        ],
        directory: None,
        environment: BTreeMap::new(),
        timeout_ms: 120_000,
        output_limit: 1024,
    };
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let server_task = ::tokio::spawn(
        endpoint
            .clone()
            .serve_with_shutdown(server, std::future::pending()),
    );
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;
    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &Frame::new(Message::Command(abrupt_command)),
        deadline,
    )
    .await;
    ::tokio::time::timeout(Duration::from_secs(2), async {
        while !::tokio::fs::try_exists(&abrupt_pid_file).await.unwrap() {
            ::tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("abrupt execution fixture should record its descendant");
    server_task.abort();
    let join_result = join_fixture(server_task, deadline).await;
    assert!(matches!(join_result, Err(error) if error.is_cancelled()));
    ::tokio::time::timeout(Duration::from_secs(2), async {
        while endpoint
            .execution
            .as_ref()
            .unwrap()
            .active_execution_cancellations
            .lock()
            .unwrap()
            .contains_key(&format!(
                "execution/{}/{}",
                session_id.into_uuid(),
                abrupt_request.into_uuid()
            ))
        {
            ::tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("abrupt serving cancellation must drain execution through supervision");
    let retained = worktrees
        .join("main")
        .join(format!("session-{}", session_id.into_uuid()));
    assert_eq!(
        ::tokio::fs::read_to_string(retained.join("first-retained"))
            .await
            .unwrap(),
        "saved\n"
    );
    assert_eq!(
        ::tokio::fs::read_to_string(retained.join("second-retained"))
            .await
            .unwrap(),
        "saved\n"
    );
    let abrupt_pid = ::tokio::fs::read_to_string(&abrupt_pid_file)
        .await
        .unwrap()
        .trim()
        .parse::<u32>()
        .unwrap();
    if let Ok(status) = std::fs::read_to_string(format!("/proc/{abrupt_pid}/stat")) {
        assert_eq!(status.split_whitespace().nth(2), Some("Z"));
    }
    drop(transport);
    drop(endpoint);
    std::fs::remove_dir_all(root).unwrap();
}
#[cfg(target_os = "linux")]
#[::tokio::test]
async fn graceful_shutdown_after_model_tool_cancellation_succeeds() {
    let root = std::env::temp_dir().join(format!(
        "tau-model-tool-shutdown-e2e-{}",
        id_base::Id::new_v4().unwrap()
    ));
    let repository = root.join("repository");
    let worktrees = root.join("worktrees");
    ::tokio::fs::create_dir_all(&repository).await.unwrap();
    git_fixture(&repository, &["init", "-b", "main"]).await;
    git_fixture(
        &repository,
        &["config", "user.email", "tau@example.invalid"],
    )
    .await;
    git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
    ::tokio::fs::write(repository.join("README"), b"fixture")
        .await
        .unwrap();
    git_fixture(&repository, &["add", "README"]).await;
    git_fixture(&repository, &["commit", "-m", "fixture"]).await;
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(TimeoutToolProvider {
            command: "sleep 300".to_owned(),
        }),
    )
    .unwrap()
    .with_approval_policy(Arc::new(agent::AutoApprove))
    .with_local_execution("main", repository, worktrees.clone(), root.join("blobs"), 1)
    .unwrap();
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
    let server_task = ::tokio::spawn(endpoint.clone().serve_with_shutdown(server, async move {
        drop(shutdown_receiver.await);
    }));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;
    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(RequestId::new().unwrap(), session_id, "run the tool"),
        deadline,
    )
    .await;
    ::tokio::time::timeout(Duration::from_secs(2), async {
        while !::tokio::fs::try_exists(
            worktrees
                .join("main")
                .join(format!("session-{}", session_id.into_uuid())),
        )
        .await
        .unwrap()
        {
            ::tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("model tool should create a worktree");
    shutdown_sender.send(()).unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
    assert!(
        ::tokio::fs::try_exists(
            worktrees
                .join("main")
                .join(format!("session-{}", session_id.into_uuid()))
        )
        .await
        .unwrap()
    );
    drop(transport);
    drop(endpoint);
    std::fs::remove_dir_all(root).unwrap();
}
#[cfg(target_os = "linux")]
#[::tokio::test]
async fn tool_call_runs_a_command_and_resolves_to_a_final_message() {
    let root = std::env::temp_dir().join(format!(
        "tau-tool-call-e2e-{}",
        id_base::Id::new_v4().unwrap()
    ));
    let repository = root.join("repository");
    let worktrees = root.join("worktrees");
    let blobs = root.join("blobs");
    ::tokio::fs::create_dir_all(&repository).await.unwrap();
    git_fixture(&repository, &["init", "-b", "main"]).await;
    git_fixture(
        &repository,
        &["config", "user.email", "tau@example.invalid"],
    )
    .await;
    git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
    ::tokio::fs::write(repository.join("README"), b"fixture")
        .await
        .unwrap();
    git_fixture(&repository, &["add", "README"]).await;
    git_fixture(&repository, &["commit", "-m", "fixture"]).await;

    let session_id = SessionId::new().unwrap();
    let database_url = format!("sqlite://{}?mode=rwc", root.join("session.db").display());
    let service = open_master(&database_url).await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let provider = ToolCallingProvider::default();
    let endpoint = MasterEndpoint::new(service.clone(), Arc::new(provider.clone()))
        .unwrap()
        .with_approval_policy(Arc::new(agent::AutoApprove))
        .with_local_execution("main", repository.clone(), worktrees, blobs, 2)
        .unwrap();
    let peer = test_peer_identity();
    let request_id = RequestId::new().unwrap();
    let response = endpoint
        .handle_command(
            Command::AppendMessage {
                request_id: request_id.into_uuid(),
                session_id: session_id.into_uuid(),
                content: "please run a command".into(),
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::ChatResponse(response) = response.message else {
        panic!("expected a chat response: {:?}", response.message);
    };
    assert_eq!(response.content, "final answer");

    let calls = provider.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    let first_round = calls.first().expect("first round request");
    assert!(
        first_round
            .tools()
            .iter()
            .any(|tool| tool.name() == "run_command")
    );
    assert!(first_round.tool_activity().is_empty());
    let second_round = calls.get(1).expect("second round request");
    let activity = second_round
        .tool_activity()
        .first()
        .expect("second round carries the resolved tool activity");
    let result = activity.results().first().expect("one tool result");
    assert_eq!(result.call_id().as_str(), "call-1");
    assert!(result.content().contains("tau-tool-output"));
    drop(calls);

    drop(endpoint);
    drop(service);
    std::fs::remove_dir_all(root).unwrap();
}
#[cfg(target_os = "linux")]
#[::tokio::test]
async fn model_timeout_cancels_tool_descendants_and_retains_the_worktree() {
    let root = std::env::temp_dir().join(format!(
        "tau-tool-timeout-e2e-{}",
        id_base::Id::new_v4().unwrap()
    ));
    let repository = root.join("repository");
    let worktrees = root.join("worktrees");
    let blobs = root.join("blobs");
    let pid_file = root.join("descendant.pid");
    ::tokio::fs::create_dir_all(&repository).await.unwrap();
    git_fixture(&repository, &["init", "-b", "main"]).await;
    git_fixture(
        &repository,
        &["config", "user.email", "tau@example.invalid"],
    )
    .await;
    git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
    ::tokio::fs::write(repository.join("README"), b"fixture")
        .await
        .unwrap();
    git_fixture(&repository, &["add", "README"]).await;
    git_fixture(&repository, &["commit", "-m", "fixture"]).await;

    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let config = MasterConfig::new(1)
        .unwrap()
        .with_model_timeout(Duration::from_secs(1))
        .unwrap();
    let command = format!(
        "echo retained > RETAINED; sleep 300 & echo $! > {} ; wait",
        pid_file.display()
    );
    let endpoint = MasterEndpoint::new(service.clone(), Arc::new(TimeoutToolProvider { command }))
        .unwrap()
        .with_config(config)
        .with_approval_policy(Arc::new(agent::AutoApprove))
        .with_local_execution("main", repository, worktrees.clone(), blobs, 1)
        .unwrap();
    let request_id = RequestId::new().unwrap();
    let error = endpoint
        .handle_command(
            Command::AppendMessage {
                request_id: request_id.into_uuid(),
                session_id: session_id.into_uuid(),
                content: "run the fixture command".into(),
            },
            &test_peer_identity(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Model, "{error:?}");
    let pid = ::tokio::fs::read_to_string(&pid_file)
        .await
        .expect("tool descendant PID is recorded")
        .trim()
        .parse::<u32>()
        .expect("tool descendant PID parses");
    let status = std::fs::read_to_string(format!("/proc/{pid}/stat"));
    if let Ok(status) = status {
        assert_eq!(
            status.split_whitespace().nth(2),
            Some("Z"),
            "cancelled tool descendant must not remain running"
        );
    }
    assert!(
        ::tokio::fs::try_exists(
            worktrees
                .join("main")
                .join(format!("session-{}", session_id.into_uuid()))
        )
        .await
        .unwrap(),
        "cancelled tool worktree must be retained"
    );
    assert_eq!(
        ::tokio::fs::read_to_string(
            worktrees
                .join("main")
                .join(format!("session-{}", session_id.into_uuid()))
                .join("RETAINED")
        )
        .await
        .unwrap(),
        "retained\n"
    );
    assert!(
        service
            .assistant_response(session_id, request_id)
            .await
            .unwrap()
            .is_none(),
        "cancelled tool execution must not persist an assistant response"
    );
    drop(endpoint);
    drop(service);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
mod workspace;
