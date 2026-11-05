#![allow(
    unused_imports,
    reason = "these connection tests only exercise items from super, not master's prelude"
)]
use crate::prelude::*;

use super::*;

#[::tokio::test]
async fn duplicate_direct_provider_tool_ids_do_not_invoke_tools() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let invocations = Arc::new(AtomicUsize::new(0));
    let mut endpoint = MasterEndpoint::new(service, Arc::new(DuplicateToolCallProvider)).unwrap();
    endpoint.tools.insert(
        "count".to_owned(),
        Arc::new(CountingTool {
            definition: agent::ToolDefinition::try_new("count", "counts", "{}").unwrap(),
            invocations: Arc::clone(&invocations),
        }),
    );
    let request = ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap();
    let error = endpoint
        .complete_with_tools(
            &DuplicateToolCallProvider,
            RequestId::new().unwrap(),
            id_base::Id::new_v4().unwrap(),
            request,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Model);
    assert_eq!(invocations.load(Ordering::SeqCst), 0);
}
#[test]
fn endpoint_accepts_non_clone_repositories_and_redacts_debug() {
    fn assert_serving_api<R>()
    where
        R: SessionRepository + Send + Sync + 'static,
    {
        let _serve = MasterEndpoint::<R>::serve;
        let _serve_once = MasterEndpoint::<R>::serve_once;
    }

    assert_serving_api::<NonCloneRepository>();
    let endpoint = MasterEndpoint::new(
        MasterService::new(NonCloneRepository),
        Arc::new(RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        }),
    )
    .unwrap();
    let debug = format!("{endpoint:?}");
    assert!(debug.contains("MasterEndpoint"));
    assert!(debug.contains("config"));
    assert!(debug.contains("redacted"));
    assert!(!debug.contains("pairing"));
    assert!(!debug.contains("key"));
    let _cloned = endpoint.clone();
}
#[test]
fn rejects_resume_cursors_that_do_not_match_the_log() {
    let session_id = SessionId::new().unwrap();
    let mut log = event_log::EventLog::new(session_id);
    log.append(
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(1).unwrap(),
        event_log::EventPayload::SessionStarted,
    )
    .unwrap();
    let events = log.events();

    let error = validate_resume_cursor(
        events,
        Cursor {
            next_sequence: 2,
            last_hash: None,
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Protocol);
}
#[test]
fn pairing_code_is_single_use_and_requires_commit() {
    let code = "a1".repeat(protocol::PAIRING_CODE_LENGTH / 2);
    let pairing = PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap();
    assert!(
        !pairing
            .reserve(&"0".repeat(protocol::PAIRING_CODE_LENGTH))
            .unwrap()
    );
    assert!(pairing.reserve(&code).unwrap());
    assert!(!pairing.reserve(&code).unwrap());
    pairing.release().unwrap();
    assert!(pairing.reserve(&code).unwrap());
    pairing.commit().unwrap();
    assert!(!pairing.reserve(&code).unwrap());
}
#[test]
fn pairing_code_rejects_weak_or_long_lived_configuration() {
    PairingCode::new("123456", Duration::from_secs(60)).unwrap_err();
    PairingCode::new(
        "a1".repeat(protocol::PAIRING_CODE_LENGTH / 2),
        PAIRING_CODE_MAX_LIFETIME + Duration::from_secs(1),
    )
    .unwrap_err();
}
#[test]
fn pairing_code_locks_after_failed_attempts_and_expires() {
    let code = "b2".repeat(protocol::PAIRING_CODE_LENGTH / 2);
    let pairing = PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap();
    let wrong = "c3".repeat(protocol::PAIRING_CODE_LENGTH / 2);
    for _ in 0..PAIRING_CODE_MAX_FAILED_ATTEMPTS {
        assert!(!pairing.reserve(&wrong).unwrap());
    }
    assert!(!pairing.reserve(&code).unwrap());

    let expiring = PairingCode::new(code.clone(), Duration::from_millis(1)).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    assert!(!expiring.reserve(&code).unwrap());
}
#[test]
fn pairing_code_debug_redacts_the_secret() {
    let code = "d4".repeat(protocol::PAIRING_CODE_LENGTH / 2);
    let debug = format!(
        "{:?}",
        PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap()
    );
    assert!(debug.contains("PairingCode"));
    assert!(debug.contains("redacted"));
    assert!(!debug.contains(&code));
}
#[::tokio::test]
async fn persistent_security_rejects_unknown_peers_until_pairing_commits() {
    let server_config = ServerConfig::development().unwrap();
    let client_config = ClientConfig::development().unwrap();
    let mut client_handshake = ClientHandshake::new(client_config).unwrap();
    let mut server_handshake = ServerHandshake::new(server_config).unwrap();
    let first = client_handshake.start().unwrap();
    let second = server_handshake.receive(&first).unwrap().unwrap();
    let third = client_handshake.receive(&second).unwrap().unwrap();
    assert!(server_handshake.receive(&third).unwrap().is_none());
    let peer = client_handshake.finish().unwrap().peer_identity().clone();

    let root = std::env::temp_dir().join(format!(
        "tau-master-security-{}",
        id_base::Id::new_v4().unwrap()
    ));
    let key_store: Arc<dyn KeyStore> = Arc::new(FileKeyStore::new(&root));
    let identity = ServerConfig::development().unwrap().static_key().clone();
    let security = SecurityState::persistent(
        identity,
        key_store,
        "master".to_owned(),
        vec![],
        None,
        MasterTaskOwner::new(),
    );

    assert_eq!(
        security.require_trusted(&peer).unwrap_err().kind(),
        ErrorKind::Pairing
    );
    security.trust(&peer).await.unwrap();
    security.require_trusted(&peer).unwrap();
    drop(std::fs::remove_dir_all(root));
}
#[test]
fn pairing_code_is_single_use() {
    let code = "12".repeat(protocol::PAIRING_CODE_LENGTH / 2);
    let pairing = PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap();
    assert!(
        !pairing
            .reserve(&"34".repeat(protocol::PAIRING_CODE_LENGTH / 2))
            .unwrap()
    );
    assert!(pairing.reserve(&code).unwrap());
    assert!(!pairing.reserve(&code).unwrap());
    pairing.commit().unwrap();
    assert!(!pairing.reserve(&code).unwrap());
}
#[test]
fn pairing_reservation_releases_on_cancellation_drop() {
    let code = "56".repeat(protocol::PAIRING_CODE_LENGTH / 2);
    let pairing = PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap();
    assert!(pairing.reserve(&code).unwrap());
    {
        let _reservation = PairingReservation::new(&pairing);
    }
    assert!(pairing.reserve(&code).unwrap());
}
#[::tokio::test]
async fn resume_returns_bounded_pages_and_truthful_completion() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    for index in 0..(RESUME_PAGE_EVENTS + 2) {
        service
            .append_message(
                session_id,
                Timestamp::now_utc(),
                format!("resume event {index}"),
            )
            .await
            .unwrap();
    }
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let mut cursor = Cursor::beginning();
    let mut sequences = Vec::new();
    for _ in 0..3 {
        let response = endpoint
            .handle_resume(ResumeRequest {
                request_id: RequestId::new().unwrap().into_uuid(),
                session_id: session_id.into_uuid(),
                cursor,
            })
            .await
            .unwrap();
        let Message::Sync(sync) = response.message else {
            panic!("expected bounded sync response");
        };
        assert!(sync.events.len() <= RESUME_PAGE_EVENTS);
        sequences.extend(sync.events.iter().map(|event| event.sequence));
        cursor = sync.cursor;
        if sync.complete {
            assert_eq!(sequences.len(), RESUME_PAGE_EVENTS + 3);
            break;
        }
    }

    assert_eq!(sequences.len(), RESUME_PAGE_EVENTS + 3);
    assert!(sequences.windows(2).all(|pair| {
        pair.first()
            .zip(pair.get(1))
            .is_some_and(|(previous, current)| *current == *previous + 1)
    }));
    assert_eq!(sequences.first(), Some(&1));
    assert_eq!(sequences.last(), Some(&(RESUME_PAGE_EVENTS as u64 + 3)));
    assert_eq!(cursor.next_sequence, RESUME_PAGE_EVENTS as u64 + 4);
}
#[::tokio::test]
async fn resume_rejects_an_event_that_cannot_fit_a_frame() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    service
        .append_message(
            session_id,
            Timestamp::now_utc(),
            "x".repeat(codec_json::DEFAULT_MAX_FRAME_SIZE - 512),
        )
        .await
        .unwrap();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let error = endpoint
        .handle_resume(ResumeRequest {
            request_id: RequestId::new().unwrap().into_uuid(),
            session_id: session_id.into_uuid(),
            cursor: Cursor::beginning(),
        })
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Resource);
    assert_eq!(wire_error(&error).code, WireErrorCode::ResourceLimit);
}
#[::tokio::test]
async fn resume_rejects_an_event_that_exceeds_the_text_resource_limit() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    service
        .append_message(
            session_id,
            Timestamp::now_utc(),
            "x".repeat(protocol::MAX_TEXT_RESOURCE_BYTES + 1),
        )
        .await
        .unwrap();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let error = endpoint
        .handle_resume(ResumeRequest {
            request_id: RequestId::new().unwrap().into_uuid(),
            session_id: session_id.into_uuid(),
            cursor: Cursor::beginning(),
        })
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Resource);
    assert_eq!(wire_error(&error).code, WireErrorCode::ResourceLimit);
    assert_eq!(
        wire_error(&error).message,
        "outbound protocol resource exceeds its limit"
    );
}
#[::tokio::test]
async fn persistent_key_store_load_runs_off_executor_workers() {
    #[derive(Clone)]
    struct DelayedKeyStore {
        identity: NoiseKeyPair,
        delay: Duration,
        completed: Arc<AtomicBool>,
    }

    impl KeyStore for DelayedKeyStore {
        fn load_identity(&self, _: &str) -> Result<Option<NoiseKeyPair>, key_store::Error> {
            std::thread::sleep(self.delay);
            Ok(Some(self.identity.clone()))
        }

        fn save_identity(&self, _: &str, _: &NoiseKeyPair) -> Result<(), key_store::Error> {
            Ok(())
        }

        fn load_device_credential(
            &self,
            _: &str,
        ) -> Result<Option<key_store::DeviceCredential>, key_store::Error> {
            Ok(None)
        }

        fn save_device_credential(
            &self,
            _: &str,
            _: &key_store::DeviceCredential,
        ) -> Result<(), key_store::Error> {
            Ok(())
        }

        fn load_trusted_peers(&self, _: &str) -> Result<Vec<Vec<u8>>, key_store::Error> {
            std::thread::sleep(self.delay);
            self.completed.store(true, Ordering::SeqCst);
            Ok(Vec::new())
        }

        fn trust_peer(&self, _: &str, _: &[u8]) -> Result<(), key_store::Error> {
            Ok(())
        }
    }

    let service = open_master("sqlite::memory:").await.unwrap();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let identity = ServerConfig::development().unwrap().static_key().clone();
    let store = Arc::new(DelayedKeyStore {
        identity,
        delay: Duration::from_millis(100),
        completed: Arc::new(AtomicBool::new(false)),
    });
    let store_for_endpoint: Arc<dyn KeyStore> = store.clone();
    let task_owner = MasterTaskOwner::new();
    let mut endpoint = Box::pin(MasterEndpoint::with_key_store_async(
        service,
        Some(Arc::new(provider)),
        store_for_endpoint,
        "master",
        None,
        &task_owner,
    ));
    ::tokio::select! {
        _result = &mut endpoint => panic!("key-store load unexpectedly completed early"),
        _ = ::tokio::time::sleep(Duration::from_millis(20)) => {}
    }
    drop(endpoint);
    task_owner.drain(Duration::from_secs(1)).await.unwrap();
    assert!(store.completed.load(Ordering::SeqCst));
}
#[test]
fn wire_errors_are_safe_and_keep_command_correlation() {
    let request_id = id_base::Id::new_v4().unwrap();
    let frame = Frame::new(Message::Command(Command::CompleteSession {
        request_id,
        session_id: id_base::Id::new_v4().unwrap(),
    }));
    let error = master_err!(Model, "provider secret must not escape");
    let response = error_frame_for_test(&frame, &error);
    let Message::Error {
        request_id: response_id,
        error,
    } = response.message
    else {
        panic!("expected wire error");
    };
    assert_eq!(response_id, Some(request_id));
    assert_eq!(error.code, WireErrorCode::Internal);
    assert_eq!(error.message, "model request failed");
    assert!(!error.message.contains("secret"));
}
#[test]
fn service_and_protocol_errors_keep_semantic_wire_categories() {
    let service_error = master_services::Error::new(
        master_services::ErrorKind::InvalidRequest,
        "private session diagnostic",
    );
    let service_error = master_err!(Service, "service operation failed", service_error,);
    let wire = wire_error(&service_error);
    assert_eq!(wire.code, WireErrorCode::NotFound);
    assert_eq!(wire.message, "session was not found");

    let protocol_errors = [
        protocol::Error::new(
            protocol::ErrorKind::InvalidTimestamp,
            "private timestamp diagnostic",
        ),
        protocol::Error::new(
            protocol::ErrorKind::InvalidChatResponse,
            "private response diagnostic",
        ),
        protocol::Error::new(
            protocol::ErrorKind::InvalidCorrelation,
            "private correlation diagnostic",
        ),
        protocol::Error::new(
            protocol::ErrorKind::InvalidPairingCode,
            "private pairing diagnostic",
        ),
        protocol::Error::new(
            protocol::ErrorKind::InvalidPairingCredential,
            "private credential diagnostic",
        ),
        protocol::Error::new(
            protocol::ErrorKind::UnsupportedVersion { version: 99 },
            "private version diagnostic",
        ),
    ];
    for protocol_error in protocol_errors {
        let expected = WireError::from_protocol_error(&protocol_error);
        let master_error = master_err!(Protocol, "protocol operation failed", protocol_error,);
        assert_eq!(wire_error(&master_error), expected);
    }
}
#[::tokio::test]
async fn loopback_append_correlates_exact_request_and_committed_event() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let request_id = RequestId::new().unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = RecordingProvider {
        calls: Arc::clone(&calls),
        result: ProviderResult::Success("world".to_owned()),
    };

    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;

    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "hello"),
        deadline,
    )
    .await;
    let Message::ChatResponse(response) = response.message else {
        panic!("expected chat response");
    };
    assert_eq!(response.request_id, request_id.into_uuid());
    assert_eq!(response.session_id, session_id.into_uuid());
    assert_eq!(response.content, "world");
    let events = verification_service.events(session_id).await.unwrap();
    assert_eq!(events.len(), 3);
    let [_, user_event, assistant_event] = events.as_slice() else {
        panic!("session has exactly three events");
    };
    assert!(matches!(
        user_event.payload(),
        event_log::EventPayload::Message { content } if content == "hello"
    ));
    assert_eq!(response.user_event, to_wire_event(user_event));
    assert!(matches!(
        assistant_event.payload(),
        event_log::EventPayload::AssistantResponse(assistant)
            if assistant.request_id() == request_id && assistant.content() == "world"
    ));
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        &[(request_id, String::from("hello"), Vec::new())]
    );

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn stalled_fixture_receive_times_out_and_join_is_drained() {
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let deadline = Instant::now() + Duration::from_millis(100);
    let server_task = ::tokio::spawn(async move {
        let _connection = server.accept_until(deadline).await.unwrap();
        std::future::pending::<()>().await;
    });
    let mut transport = ClientTransport::connect_until(&format!("ws://{address}"), deadline)
        .await
        .unwrap();

    let error = transport.recv_until(deadline).await.unwrap_err();
    assert!(matches!(error.kind(), TransportErrorKind::Timeout));
    let join_result = join_fixture(server_task, deadline).await;
    assert!(matches!(join_result, Err(error) if error.is_cancelled()));
}
#[::tokio::test]
async fn stage5_loopback_client_replica_proves_committed_user_event() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let request_id = RequestId::new().unwrap();
    let content = "stage 5 message";
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = RecordingProvider {
        calls: Arc::clone(&calls),
        result: ProviderResult::Success("stage 5 model response".to_owned()),
    };
    let replica_store = SqliteReplicaStore::connect("sqlite::memory:")
        .await
        .unwrap();
    let mut client = Client::load(replica_store.clone(), session_id)
        .await
        .unwrap();

    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = Instant::now() + Duration::from_secs(5);
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;

    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &client.resume_frame(RequestId::new().unwrap()),
        deadline,
    )
    .await;
    let Message::Sync(sync) = response.message else {
        panic!("expected session resume response");
    };
    assert_eq!(client.apply_sync(sync).await.unwrap(), 1);
    assert_eq!(client.snapshot().event_count(), 1);

    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &client.append_message_command(request_id, content),
        deadline,
    )
    .await;
    let Message::ChatResponse(response) = response.message else {
        panic!("expected chat response");
    };
    assert_eq!(RequestId::from(response.request_id), request_id);
    assert_eq!(SessionId::from(response.session_id), session_id);
    assert_eq!(response.content, "stage 5 model response");
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        &[(request_id, content.to_owned(), Vec::new())]
    );

    let server_events = verification_service.events(session_id).await.unwrap();
    assert_eq!(server_events.len(), 3);
    let [start_event, user_event, assistant_event] = server_events.as_slice() else {
        panic!("session has exactly three events");
    };
    assert!(matches!(
        start_event.payload(),
        event_log::EventPayload::SessionStarted
    ));
    assert!(matches!(
        user_event.payload(),
        event_log::EventPayload::Message { content: event_content }
            if event_content == content
    ));
    assert_eq!(response.user_event, to_wire_event(user_event));
    assert!(matches!(
        assistant_event.payload(),
        event_log::EventPayload::AssistantResponse(assistant)
            if assistant.request_id() == request_id
                && assistant.content() == "stage 5 model response"
    ));
    assert_eq!(
        client
            .apply_received_event(response.user_event)
            .await
            .unwrap(),
        client_core::ApplyResult::Applied
    );
    assert_eq!(client.snapshot().event_count(), 2);

    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &client.resume_frame(RequestId::new().unwrap()),
        deadline,
    )
    .await;
    let Message::Sync(sync) = response.message else {
        panic!("expected assistant response sync");
    };
    assert_eq!(client.apply_sync(sync).await.unwrap(), 1);
    assert_eq!(client.snapshot().assistant_responses().len(), 1);

    let replica_events = replica_store.load_events(session_id).await.unwrap();
    assert_eq!(replica_events, server_events);
    assert_eq!(replica_events.len(), 3);
    let [
        replica_start_event,
        replica_user_event,
        replica_assistant_event,
    ] = replica_events.as_slice()
    else {
        panic!("replica has exactly three events");
    };
    assert!(matches!(
        replica_start_event.payload(),
        event_log::EventPayload::SessionStarted
    ));
    assert!(matches!(
        replica_user_event.payload(),
        event_log::EventPayload::Message { content: event_content }
            if event_content == content
    ));
    assert_eq!(replica_assistant_event, assistant_event);

    // A second message sent right after the first, without the
    // intervening resync above, would see its user event as a sequence
    // gap: the master commits an assistant-response event after every
    // user event, but only the user event rides back on the chat
    // response, so a client that never resyncs falls one event behind
    // on every turn.
    let second_request_id = RequestId::new().unwrap();
    let second_content = "stage 5 second message";
    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &client.append_message_command(second_request_id, second_content),
        deadline,
    )
    .await;
    let Message::ChatResponse(second_response) = response.message else {
        panic!("expected a second chat response");
    };
    assert_eq!(
        client
            .apply_received_event(second_response.user_event)
            .await
            .unwrap(),
        client_core::ApplyResult::Applied
    );

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn clean_database_creates_session_and_applies_a_followup_command() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let verification_service = service.clone();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let replica_store = SqliteReplicaStore::connect("sqlite::memory:")
        .await
        .unwrap();
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;

    let create_request = RequestId::new().unwrap();
    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &client_core::create_session_frame(create_request),
        deadline,
    )
    .await;
    let Message::CommandEvent(created) = response.message else {
        panic!(
            "expected correlated create-session event: {:?}",
            response.message
        );
    };
    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &client_core::create_session_frame(create_request),
        deadline,
    )
    .await;
    let Message::CommandEvent(replayed) = response.message else {
        panic!(
            "expected replayed create-session event: {:?}",
            response.message
        );
    };
    assert_eq!(replayed, created);
    let created_session_id = created.session_id;
    let mut client = Client::from_created_response(replica_store.clone(), create_request, created)
        .await
        .unwrap();
    assert_eq!(client.snapshot().event_count(), 1);

    // A distinct request id now creates a second, distinct session
    // instead of conflicting with the first: multi-session support means
    // "no cached id" no longer implies "the database already has one".
    let second_create = RequestId::new().unwrap();
    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &client_core::create_session_frame(second_create),
        deadline,
    )
    .await;
    let Message::CommandEvent(second_created) = response.message else {
        panic!(
            "expected correlated create-session event: {:?}",
            response.message
        );
    };
    assert_ne!(second_created.session_id, created_session_id);

    let checkpoint_request = RequestId::new().unwrap();
    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &client.create_checkpoint_command(checkpoint_request, "bootstrapped"),
        deadline,
    )
    .await;
    let Message::CommandEvent(checkpoint) = response.message else {
        panic!("expected correlated checkpoint event");
    };
    client
        .apply_command_event(checkpoint_request, checkpoint)
        .await
        .unwrap();
    assert_eq!(client.snapshot().event_count(), 2);
    assert_eq!(
        client
            .snapshot()
            .checkpoints()
            .first()
            .expect("checkpoint is projected")
            .label(),
        "bootstrapped"
    );

    let session_id = client.session_id();
    let durable = verification_service.events(session_id).await.unwrap();
    assert_eq!(durable.len(), 2);
    assert!(matches!(
        durable.get(1).expect("checkpoint event is durable").payload(),
        event_log::EventPayload::Checkpoint { label } if label == "bootstrapped"
    ));
    assert_eq!(
        replica_store.load_events(session_id).await.unwrap(),
        durable
    );

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn loopback_provider_failure_is_safe_and_user_event_is_durable() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let request_id = RequestId::new().unwrap();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Failure {
            kind: agent::ErrorKind::RequestFailed,
            message: "provider secret sentinel".to_owned(),
        },
    };
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;

    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "hello"),
        deadline,
    )
    .await;
    let Message::Error {
        request_id: response_id,
        error,
    } = response.message
    else {
        panic!("expected provider error");
    };
    assert_eq!(response_id, Some(request_id.into_uuid()));
    assert_eq!(error.code, WireErrorCode::Internal);
    assert_eq!(error.message, "model request failed");
    assert!(!error.message.contains("sentinel"));
    assert_eq!(
        verification_service.events(session_id).await.unwrap().len(),
        2
    );

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn invalid_model_input_is_rejected_before_durable_append() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = RecordingProvider {
        calls: Arc::clone(&calls),
        result: ProviderResult::Success("must not be returned".to_owned()),
    };
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;
    let empty_request_id = RequestId::new().unwrap();
    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(empty_request_id, session_id, ""),
        deadline,
    )
    .await;
    let Message::Error {
        request_id: response_id,
        error,
    } = response.message
    else {
        panic!("expected invalid model error");
    };
    assert_eq!(response_id, Some(empty_request_id.into_uuid()));
    assert_eq!(error.code, WireErrorCode::Internal);
    assert_eq!(error.message, "model request failed");

    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(
        verification_service.events(session_id).await.unwrap().len(),
        1
    );
    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn oversized_model_input_is_rejected_before_durable_append() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = RecordingProvider {
        calls: Arc::clone(&calls),
        result: ProviderResult::Success("must not be returned".to_owned()),
    };
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let peer = test_peer_identity();
    let request_id = RequestId::new().unwrap();
    let error = endpoint
        .handle_command(
            Command::AppendMessage {
                request_id: request_id.into_uuid(),
                session_id: session_id.into_uuid(),
                content: "x".repeat(64 * 1024 + 1),
            },
            &peer,
        )
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Model);
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(
        verification_service.events(session_id).await.unwrap().len(),
        1
    );
}
#[::tokio::test]
async fn append_message_without_a_configured_provider_returns_a_clean_error() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let endpoint = MasterEndpoint::without_provider(service).unwrap();
    let peer = test_peer_identity();
    let request_id = RequestId::new().unwrap();
    let error = endpoint
        .handle_command(
            Command::AppendMessage {
                request_id: request_id.into_uuid(),
                session_id: session_id.into_uuid(),
                content: "hi".to_owned(),
            },
            &peer,
        )
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Unavailable);
    assert!(error.message().contains("no model profile is configured"));
}
#[::tokio::test]
async fn list_sessions_returns_created_sessions_in_order() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = RecordingProvider {
        calls: Arc::clone(&calls),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let peer = test_peer_identity();

    let first_create = endpoint
        .handle_command(
            Command::CreateSession {
                request_id: RequestId::new().unwrap().into_uuid(),
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::CommandEvent(first) = first_create.message else {
        panic!("expected correlated create-session event");
    };
    let second_create = endpoint
        .handle_command(
            Command::CreateSession {
                request_id: RequestId::new().unwrap().into_uuid(),
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::CommandEvent(second) = second_create.message else {
        panic!("expected correlated create-session event");
    };
    assert_ne!(first.session_id, second.session_id);

    let list_request_id = RequestId::new().unwrap();
    let response = endpoint
        .handle_command(
            Command::ListSessions {
                request_id: list_request_id.into_uuid(),
                after: id_base::Id::nil(),
                page_sessions: 10,
            },
            &peer,
        )
        .await
        .unwrap();
    let Message::SessionList(list) = response.message else {
        panic!("expected session list response: {:?}", response.message);
    };
    assert_eq!(list.request_id, list_request_id.into_uuid());
    assert!(!list.has_more);
    let ids: Vec<_> = list
        .sessions
        .iter()
        .map(|summary| summary.session_id)
        .collect();
    assert_eq!(ids, [first.session_id, second.session_id]);
}
#[::tokio::test]
async fn untrusted_peer_is_rejected_for_list_sessions() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = RecordingProvider {
        calls: Arc::clone(&calls),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let root = std::env::temp_dir().join(format!(
        "tau-master-list-sessions-security-{}",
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
    .unwrap();
    let peer = test_peer_identity();
    let error = endpoint
        .handle_command(
            Command::ListSessions {
                request_id: RequestId::new().unwrap().into_uuid(),
                after: id_base::Id::nil(),
                page_sessions: 10,
            },
            &peer,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Pairing);
    drop(std::fs::remove_dir_all(root));
}
#[test]
fn oversized_wire_text_maps_to_resource_limit_before_endpoint_dispatch() {
    let frame = append_frame(
        RequestId::new().unwrap(),
        SessionId::new().unwrap(),
        &"x".repeat(protocol::MAX_TEXT_RESOURCE_BYTES + 1),
    );
    let codec = JsonCodec::default();
    let plaintext = codec.encode(&frame).unwrap();

    let IncomingFrame::TextResourceLimit(error) =
        decode_incoming_frame(&codec, &plaintext).unwrap()
    else {
        panic!("expected oversized text to stop before frame dispatch");
    };
    assert_eq!(error.code, WireErrorCode::ResourceLimit);
    assert_eq!(error.message, "text resource exceeds protocol limit");
}
#[test]
fn outbound_resource_failures_map_to_a_stable_wire_error() {
    let codec = JsonCodec::default();
    let oversized_text = Frame::new(Message::Error {
        request_id: None,
        error: WireError::new(
            WireErrorCode::Internal,
            "x".repeat(protocol::MAX_TEXT_RESOURCE_BYTES + 1),
        ),
    });
    let error = encode_outbound_frame(&codec, &oversized_text).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Resource);
    assert_eq!(wire_error(&error).code, WireErrorCode::ResourceLimit);

    let oversized_plaintext = Frame::new(Message::Error {
        request_id: None,
        error: WireError::new(
            WireErrorCode::Internal,
            "x".repeat(secure_channel::MAX_PLAINTEXT_SIZE),
        ),
    });
    let error = encode_outbound_frame(&codec, &oversized_plaintext).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Resource);
    assert_eq!(wire_error(&error).code, WireErrorCode::ResourceLimit);
}
#[::tokio::test]
async fn same_request_replay_returns_durable_response_without_provider_recall() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let request_id = RequestId::new().unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let provider = RecordingProvider {
        calls: Arc::clone(&calls),
        result: ProviderResult::Success("world".to_owned()),
    };
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;
    let command = append_frame(request_id, session_id, "hello");

    let first = roundtrip_until(&mut transport, &mut channel, &codec, &command, deadline).await;
    let second = roundtrip_until(&mut transport, &mut channel, &codec, &command, deadline).await;
    let Message::ChatResponse(first) = first.message else {
        panic!("expected first chat response");
    };
    let Message::ChatResponse(second) = second.message else {
        panic!("expected replay chat response");
    };
    assert_eq!(first, second);
    assert_eq!(
        verification_service.events(session_id).await.unwrap().len(),
        3
    );
    assert_eq!(calls.lock().unwrap().len(), 1);

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn concurrent_duplicate_messages_share_one_provider_completion() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let request_id = RequestId::new().unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("world".to_owned()),
        }),
    )
    .unwrap();
    let command = Command::AppendMessage {
        request_id: request_id.into_uuid(),
        session_id: session_id.into_uuid(),
        content: "hello".to_owned(),
    };
    let peer = test_peer_identity();
    let second_endpoint = endpoint.clone();
    let (first, second) = ::tokio::join!(
        endpoint.handle_command(command.clone(), &peer),
        second_endpoint.handle_command(command, &peer),
    );
    assert_eq!(first.unwrap(), second.unwrap());
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(
        verification_service.events(session_id).await.unwrap().len(),
        3
    );
}
#[::tokio::test]
async fn provider_success_then_persist_failure_is_recoverable_but_may_recall_provider() {
    let session_id = SessionId::new().unwrap();
    let inner = session_sqlite::SqliteSessionRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let verification = inner.clone();
    let service = MasterService::new(FailNextAssistantRepository {
        inner,
        fail_next: Arc::new(AtomicBool::new(true)),
        fail_next_execution: Arc::new(AtomicBool::new(false)),
    });
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let request_id = RequestId::new().unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("world".to_owned()),
        }),
    )
    .unwrap();
    let command = Command::AppendMessage {
        request_id: request_id.into_uuid(),
        session_id: session_id.into_uuid(),
        content: "hello".to_owned(),
    };
    let peer = test_peer_identity();

    let error = endpoint
        .handle_command(command.clone(), &peer)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Service);
    assert_eq!(
        verification
            .load_session(session_id)
            .await
            .unwrap()
            .unwrap()
            .events()
            .len(),
        2
    );

    let recovered = endpoint
        .handle_command(command.clone(), &peer)
        .await
        .unwrap();
    assert!(matches!(recovered.message, Message::ChatResponse(_)));
    assert_eq!(calls.lock().unwrap().len(), 2);
    assert_eq!(
        verification
            .load_session(session_id)
            .await
            .unwrap()
            .unwrap()
            .events()
            .len(),
        3
    );

    endpoint.handle_command(command, &peer).await.unwrap();
    assert_eq!(calls.lock().unwrap().len(), 2);
}
#[::tokio::test]
async fn invalid_provider_response_is_safe_and_correlated() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let request_id = RequestId::new().unwrap();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Failure {
            kind: agent::ErrorKind::InvalidResponse,
            message: "oversized provider response sentinel".to_owned(),
        },
    };
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let server_task = ::tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;

    let response = roundtrip_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "hello"),
        deadline,
    )
    .await;
    let Message::Error {
        request_id: response_id,
        error,
    } = response.message
    else {
        panic!("expected invalid provider response error");
    };
    assert_eq!(response_id, Some(request_id.into_uuid()));
    assert_eq!(error.code, WireErrorCode::Internal);
    assert_eq!(error.message, "model request failed");
    assert!(!error.message.contains("oversized"));

    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn idle_accept_timeout_does_not_stop_the_endpoint() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let config = MasterConfig::new(4)
        .unwrap()
        .with_io_timeout(Duration::from_millis(20))
        .unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider))
        .unwrap()
        .with_config(config);
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
    let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
        drop(shutdown_receiver.await);
    }));
    let deadline = fixture_deadline();

    ::tokio::time::sleep(Duration::from_millis(80)).await;
    let (mut transport, _, _) = connect_test_client_until(address, deadline).await;
    transport.close_until(deadline).await.unwrap();
    shutdown_sender.send(()).unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn masters_max_connections_constrains_transport_accept() {
    // Regression: binding at `endpoint.config().max_connections()`, as `run_master`
    // does, must back off at master's configured cap, not transport-server's default.
    let service = open_master("sqlite::memory:").await.unwrap();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let config = MasterConfig::new(1).unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider))
        .unwrap()
        .with_config(config);
    let server = ServerTransport::bind_with_limits(
        "127.0.0.1:0",
        transport_server::TransportConfig::default(),
        endpoint.config().max_connections(),
    )
    .await
    .unwrap();
    let address = server.local_addr().unwrap();
    let deadline = fixture_deadline();

    let first_client_url = format!("ws://{address}");
    let (first_client_result, first_connection_result) = ::tokio::join!(
        ClientTransport::connect_until(&first_client_url, deadline),
        server.accept_until(deadline),
    );
    let _first_client = first_client_result.unwrap();
    let first_connection = first_connection_result.unwrap();

    let second_client_task = ::tokio::spawn(async move {
        ClientTransport::connect_until(&format!("ws://{address}"), fixture_deadline()).await
    });
    let short_deadline = Instant::now() + Duration::from_millis(200);
    assert!(
        server.accept_until(short_deadline).await.is_err(),
        "accept should back off once master's cap of 1 connection is in use"
    );

    drop(first_connection);
    let second_connection = server.accept_until(deadline).await.unwrap();
    drop(second_connection);
    second_client_task.abort();
}
#[::tokio::test]
async fn expected_peer_fault_does_not_stop_other_clients() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("survived".to_owned()),
    };
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
    let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
        drop(shutdown_receiver.await);
    }));
    let deadline = fixture_deadline();

    let (mut invalid_transport, _, _) = connect_test_client_until(address, deadline).await;
    invalid_transport
        .send_until(vec![0_u8].into(), deadline)
        .await
        .unwrap();
    drop(invalid_transport);

    let (mut valid_transport, mut channel, codec) =
        connect_test_client_until(address, deadline).await;
    let response = roundtrip_until(
        &mut valid_transport,
        &mut channel,
        &codec,
        &append_frame(RequestId::new().unwrap(), session_id, "still serving"),
        deadline,
    )
    .await;
    assert!(matches!(response.message, Message::ChatResponse(_)));

    valid_transport.close_until(deadline).await.unwrap();
    shutdown_sender.send(()).unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}
#[::tokio::test]
async fn unexpected_handler_cancellation_is_supervised_as_fatal() {
    let task = ::tokio::spawn(std::future::pending::<Result<(), Error>>());
    task.abort();
    let result = supervised_handler_result(task.await);
    assert!(matches!(result, Err(error) if error.kind() == ErrorKind::Lifecycle));
}
#[::tokio::test]
async fn timed_out_handler_cleanup_failure_is_supervised() {
    while take_process_supervisor_error().unwrap().is_some() {}
    let root = std::env::temp_dir().join(format!(
        "tau-handler-supervisor-{}",
        id_base::Id::new_v4().unwrap()
    ));
    let service = open_master("sqlite::memory:").await.unwrap();
    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        }),
    )
    .unwrap()
    .with_local_execution(
        "main",
        root.join("repository"),
        root.join("worktrees"),
        root.join("blobs"),
        1,
    )
    .unwrap();
    let execution = endpoint.execution.clone().unwrap();
    let cancellation = Cancellation::default();
    let _registration = execution
        .install_execution_cancellation("supervisor-test".to_owned(), cancellation.clone())
        .unwrap();
    let mut owner = HandlerTaskOwner::new(Some(execution));
    owner.handlers.spawn(async move {
        while !cancellation.is_cancelled() {
            ::tokio::task::yield_now().await;
        }
        Err(master_err!(Lifecycle, "injected handler cleanup failure"))
    });
    let drain = drain_handlers(&mut owner.handlers, Duration::from_nanos(1)).await;
    assert!(drain.timed_out);
    drop(owner);

    let error = ::tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Some(error) = take_process_supervisor_error().unwrap() {
                break error;
            }
            ::tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("cleanup supervisor should report the handler failure");
    assert_eq!(error.kind(), ErrorKind::Lifecycle);
    assert_eq!(error.message(), "injected handler cleanup failure");
}
#[::tokio::test]
async fn owned_blocking_tasks_are_joined_during_drain() {
    let owner = BlockingTaskOwner::new();
    let completed = Arc::new(AtomicBool::new(false));
    let task_completed = Arc::clone(&completed);
    let task = ::tokio::task::spawn_blocking(move || {
        std::thread::sleep(Duration::from_millis(20));
        task_completed.store(true, Ordering::SeqCst);
    });
    owner.track(task).unwrap();
    assert!(owner.drain(Duration::from_secs(1)).await.is_none());
    assert!(completed.load(Ordering::SeqCst));
}
#[::tokio::test]
async fn successful_owned_profile_tasks_do_not_accumulate_handles() {
    let owner = MasterTaskOwner::new();
    for value in 0..8 {
        assert_eq!(
            run_owned_profile_task(&owner, move || Ok(value))
                .await
                .unwrap(),
            value
        );
        assert_eq!(owner.blocking_tasks.task_count(), 0);
    }
}
#[::tokio::test]
async fn cancelled_owned_profile_task_remains_owned_for_drain() {
    let owner = MasterTaskOwner::new();
    let task_owner = owner.clone();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let task_barrier = Arc::clone(&barrier);
    let (started_sender, started_receiver) = ::tokio::sync::oneshot::channel();
    let waiter = ::tokio::spawn(async move {
        run_owned_profile_task(&task_owner, move || {
            let _send_result = started_sender.send(());
            task_barrier.wait();
            Ok(())
        })
        .await
    });
    started_receiver.await.unwrap();
    waiter.abort();
    let join = waiter.await;
    assert!(matches!(join, Err(error) if error.is_cancelled()));
    assert_eq!(owner.blocking_tasks.task_count(), 1);
    barrier.wait();
    owner.drain(Duration::from_secs(1)).await.unwrap();
    assert_eq!(owner.blocking_tasks.task_count(), 0);
}
#[::tokio::test]
async fn blocking_task_drain_reports_first_failure_and_joins_remaining_tasks() {
    let owner = BlockingTaskOwner::new();
    let completed = Arc::new(AtomicBool::new(false));
    let task_completed = Arc::clone(&completed);
    let completing = ::tokio::task::spawn_blocking(move || {
        task_completed.store(true, Ordering::SeqCst);
    });
    let panicking = ::tokio::task::spawn_blocking(|| {
        panic!("blocking task failure fixture");
    });
    owner.track(completing).unwrap();
    owner.track(panicking).unwrap();

    let error = owner
        .drain(Duration::from_secs(1))
        .await
        .expect("panicking blocking task should be reported");
    assert_eq!(error.kind(), ErrorKind::Lifecycle);
    assert!(completed.load(Ordering::SeqCst));
    assert!(owner.drain(Duration::from_secs(1)).await.is_none());
}
#[::tokio::test]
async fn poisoned_blocking_registry_retains_task_for_drain() {
    let owner = Arc::new(BlockingTaskOwner::new());
    let poisoned_owner = Arc::clone(&owner);
    let _panic = std::thread::spawn(move || {
        let _guard = poisoned_owner.tasks.lock().unwrap();
        panic!("poison blocking task registry fixture");
    })
    .join();
    let completed = Arc::new(AtomicBool::new(false));
    let task_completed = Arc::clone(&completed);
    let task = ::tokio::task::spawn_blocking(move || {
        task_completed.store(true, Ordering::SeqCst);
    });

    let error = owner.track(task).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Lifecycle);
    assert!(owner.drain(Duration::from_secs(1)).await.is_some());
    assert!(completed.load(Ordering::SeqCst));
}
#[::tokio::test]
async fn blocking_task_timeout_retains_handles_for_follow_up_drain() {
    let owner = BlockingTaskOwner::new();
    let completed = Arc::new(AtomicBool::new(false));
    let task_completed = Arc::clone(&completed);
    let task = ::tokio::task::spawn_blocking(move || {
        std::thread::sleep(Duration::from_millis(100));
        task_completed.store(true, Ordering::SeqCst);
    });
    owner.track(task).unwrap();

    let error = owner
        .drain(Duration::from_millis(10))
        .await
        .expect("short blocking drain should time out");
    assert_eq!(error.kind(), ErrorKind::Lifecycle);
    assert!(!completed.load(Ordering::SeqCst));
    assert!(owner.drain(Duration::from_secs(1)).await.is_none());
    assert!(completed.load(Ordering::SeqCst));
}
#[::tokio::test]
async fn security_drain_returns_at_its_finite_deadline() {
    let security = SecurityState::development().unwrap();
    let completed = Arc::new(AtomicBool::new(false));
    let task_completed = Arc::clone(&completed);
    let task = ::tokio::task::spawn_blocking(move || {
        std::thread::sleep(Duration::from_millis(150));
        task_completed.store(true, Ordering::SeqCst);
    });
    security.task_owner.blocking_tasks.track(task).unwrap();

    let started = Instant::now();
    let error = security
        .drain_blocking_tasks(Duration::from_millis(10))
        .await
        .expect("finite security drain should report its timeout");
    assert_eq!(error.kind(), ErrorKind::Lifecycle);
    assert!(started.elapsed() < Duration::from_millis(100));
    assert!(!completed.load(Ordering::SeqCst));

    security
        .task_owner
        .drain(Duration::from_secs(1))
        .await
        .unwrap();
    assert!(completed.load(Ordering::SeqCst));
}
#[::tokio::test]
async fn blocking_task_failure_after_timeout_remains_observable() {
    let owner = BlockingTaskOwner::new();
    let task = ::tokio::task::spawn_blocking(|| {
        std::thread::sleep(Duration::from_millis(40));
        panic!("blocking task failure after timeout fixture");
    });
    owner.track(task).unwrap();

    let timeout_error = owner
        .drain(Duration::from_millis(5))
        .await
        .expect("short blocking drain should time out");
    assert_eq!(timeout_error.kind(), ErrorKind::Lifecycle);
    ::tokio::time::sleep(Duration::from_millis(60)).await;

    let failure = owner
        .drain(Duration::from_secs(1))
        .await
        .expect("follow-up drain should report the task failure");
    assert_eq!(failure.kind(), ErrorKind::Lifecycle);
}
#[::tokio::test]
async fn dropped_owner_reports_blocking_failure_to_process_supervisor() {
    let owner = MasterTaskOwner::new();
    let task = ::tokio::task::spawn_blocking(|| {
        panic!("process supervisor failure fixture");
    });
    owner.blocking_tasks.track(task).unwrap();
    drop(owner);

    let error = ::tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Some(error) = take_process_supervisor_error().unwrap() {
                break error;
            }
            ::tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("process supervisor should report the blocking failure");
    assert_eq!(error.kind(), ErrorKind::Lifecycle);
}
#[::tokio::test]
async fn dropped_owner_transfers_blocking_join_to_process_supervisor() {
    let completed = Arc::new(AtomicBool::new(false));
    let task_completed = Arc::clone(&completed);
    let owner = MasterTaskOwner::new();
    let task = ::tokio::task::spawn_blocking(move || {
        std::thread::sleep(Duration::from_millis(40));
        task_completed.store(true, Ordering::SeqCst);
    });
    owner.blocking_tasks.track(task).unwrap();
    drop(owner);

    ::tokio::time::timeout(Duration::from_secs(1), async {
        while !completed.load(Ordering::SeqCst) {
            ::tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("process supervisor should drain a cancelled owner");
    assert!(completed.load(Ordering::SeqCst));
}
#[::tokio::test]
async fn shutdown_cancels_stalled_handshake() {
    let service = open_master("sqlite::memory:").await.unwrap();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("world".to_owned()),
    };
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
    let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
        drop(shutdown_receiver.await);
    }));
    let deadline = fixture_deadline();
    let transport = ClientTransport::connect_until(&format!("ws://{address}"), deadline)
        .await
        .unwrap();
    shutdown_sender.send(()).unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
    drop(transport);
}
#[::tokio::test]
async fn shutdown_cancels_pending_provider() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification_service = service.clone();
    let request_id = RequestId::new().unwrap();
    let state = Arc::new(PendingState {
        started: ::tokio::sync::Notify::new(),
        dropped: AtomicBool::new(false),
    });
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(PendingProvider {
            state: Arc::clone(&state),
        }),
    )
    .unwrap();
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
    let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
        drop(shutdown_receiver.await);
    }));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;
    transport
        .send_until(
            channel
                .encrypt(
                    &codec
                        .encode(&append_frame(request_id, session_id, "hello"))
                        .unwrap(),
                )
                .unwrap()
                .into(),
            deadline,
        )
        .await
        .unwrap();
    state.started.notified().await;
    shutdown_sender.send(()).unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
    assert!(state.dropped.load(Ordering::SeqCst));
    let events = verification_service.events(session_id).await.unwrap();
    assert_eq!(events.len(), 2);
    assert!(!events.iter().any(|event| matches!(
        event.payload(),
        event_log::EventPayload::AssistantResponse(response)
            if response.request_id() == request_id
    )));
    drop(transport);
}
#[::tokio::test]
async fn cancelled_serving_future_supervises_pending_handler() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let state = Arc::new(PendingState {
        started: ::tokio::sync::Notify::new(),
        dropped: AtomicBool::new(false),
    });
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let endpoint = MasterEndpoint::new(
        service,
        Arc::new(PendingProvider {
            state: Arc::clone(&state),
        }),
    )
    .unwrap();
    let server_task =
        ::tokio::spawn(endpoint.serve_with_shutdown(server, std::future::pending::<()>()));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;
    transport
        .send_until(
            channel
                .encrypt(
                    &codec
                        .encode(&append_frame(
                            RequestId::new().unwrap(),
                            session_id,
                            "hello",
                        ))
                        .unwrap(),
                )
                .unwrap()
                .into(),
            deadline,
        )
        .await
        .unwrap();
    state.started.notified().await;
    server_task.abort();
    let join_result = join_fixture(server_task, deadline).await;
    assert!(matches!(join_result, Err(error) if error.is_cancelled()));

    ::tokio::time::timeout(Duration::from_secs(1), async {
        while !state.dropped.load(Ordering::SeqCst) {
            ::tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("cancelled serving should supervise handler cleanup");
    drop(transport);
}

struct ApprovalTestProvider;
impl ModelProvider for ApprovalTestProvider {
    fn complete<'a>(
        &'a self,
        request: ChatRequest,
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
        Box::pin(async move {
            if request.tool_activity().is_empty() {
                agent::ChatOutcome::try_tool_calls(vec![agent::ToolCall::try_new(
                    "approval-call",
                    "count",
                    "{}",
                )?])
            } else {
                agent::ChatResponse::try_new("finished").map(agent::ChatOutcome::Message)
            }
        })
    }
}

#[tokio::test]
async fn legacy_loopback_receives_approval_response_while_model_waits() {
    let session_id = SessionId::new().unwrap();
    let service = open_master("sqlite::memory:").await.unwrap();
    service
        .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
        .await
        .unwrap();
    let verification = service.clone();
    let invocations = Arc::new(AtomicUsize::new(0));
    let mut endpoint = MasterEndpoint::new(service, Arc::new(ApprovalTestProvider)).unwrap();
    endpoint.tools.insert(
        "count".to_owned(),
        Arc::new(CountingTool {
            definition: agent::ToolDefinition::try_new("count", "count calls", "{}").unwrap(),
            invocations: Arc::clone(&invocations),
        }),
    );
    let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    let server_task = tokio::spawn(endpoint.serve_once(server));
    let deadline = fixture_deadline();
    let (mut transport, mut channel, codec) = connect_test_client_until(address, deadline).await;
    let request_id = RequestId::new().unwrap();
    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &append_frame(request_id, session_id, "run"),
        deadline,
    )
    .await;
    let request = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
    let Message::ToolApprovalRequest(approval) = request.message else {
        panic!("expected approval prompt before execution")
    };
    assert_eq!(invocations.load(Ordering::SeqCst), 0);
    let respond = RequestId::new().unwrap();
    send_frame_until(
        &mut transport,
        &mut channel,
        &codec,
        &Frame::new(Message::Command(Command::RespondToolApproval {
            request_id: respond.into_uuid(),
            session_id: session_id.into_uuid(),
            approval_id: approval.approval_id,
            tool_call_id: approval.tool_call_id.clone(),
            decision: protocol::ToolApprovalResponse::Approve,
        })),
        deadline,
    )
    .await;
    let first = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
    assert!(
        matches!(first.message,Message::ToolApprovalResolved(value) if value.request_id==respond.into_uuid())
    );
    let terminal = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
    assert!(
        matches!(terminal.message,Message::ChatResponse(value) if value.request_id==request_id.into_uuid() && value.content=="finished")
    );
    assert_eq!(invocations.load(Ordering::SeqCst), 1);
    let events = verification.events(session_id).await.unwrap();
    assert!(events.iter().any(|event|matches!(event.payload(),event_log::EventPayload::ToolApprovalDecision(decision) if decision.approval_id().into_uuid()==approval.approval_id && decision.outcome()==event_log::ToolApprovalOutcome::Approved)));
    transport.close_until(deadline).await.unwrap();
    join_fixture(server_task, deadline).await.unwrap().unwrap();
}

#[tokio::test]
async fn no_client_and_cancelled_approval_denies_and_persists_outcome() {
    let (endpoint, peer) = queue_test_endpoint().await;
    let session_id = create_test_session(&endpoint, &peer).await;
    let call = agent::ToolCall::try_new("call-1", "count", "{}").unwrap();
    assert_eq!(
        endpoint
            .request_tool_approval(session_id, &call, Cancellation::default())
            .await
            .unwrap(),
        agent::Approval::Denied
    );
    let cancellation = Cancellation::default();
    cancellation.cancel();
    assert_eq!(
        endpoint
            .request_tool_approval(session_id, &call, cancellation)
            .await
            .unwrap(),
        agent::Approval::Denied
    );
    let events = endpoint
        .service
        .events(SessionId::from_uuid(session_id))
        .await
        .unwrap();
    assert!(events.iter().any(|event|matches!(event.payload(),event_log::EventPayload::ToolApprovalDecision(decision) if decision.outcome()==event_log::ToolApprovalOutcome::Disconnected)));
    assert!(events.iter().any(|event|matches!(event.payload(),event_log::EventPayload::ToolApprovalDecision(decision) if decision.outcome()==event_log::ToolApprovalOutcome::Cancelled)));
}

#[tokio::test]
async fn pending_approval_timeout_and_cancellation_are_durable_denials() {
    let (endpoint, peer) = queue_test_endpoint().await;
    let endpoint = endpoint.with_config(
        MasterConfig::default()
            .with_model_timeout(Duration::from_millis(100))
            .unwrap(),
    );
    let session_id = create_test_session(&endpoint, &peer).await;
    let mut subscription = endpoint.approvals.subscribe().unwrap();
    let call = agent::ToolCall::try_new("timeout-call", "count", "{}").unwrap();
    let denied = tokio::time::timeout(
        Duration::from_secs(1),
        endpoint.request_tool_approval(session_id, &call, Cancellation::default()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(denied, agent::Approval::Denied);
    let cancellation = Cancellation::default();
    let waiting = endpoint.request_tool_approval(session_id, &call, cancellation.clone());
    let cancel = async {
        let _first = subscription.recv().await.unwrap();
        let _second = subscription.recv().await.unwrap();
        cancellation.cancel();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::join!(waiting, cancel)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap(), agent::Approval::Denied);
    let events = endpoint
        .service
        .events(SessionId::from_uuid(session_id))
        .await
        .unwrap();
    assert!(events.iter().any(|event|matches!(event.payload(),event_log::EventPayload::ToolApprovalDecision(decision) if decision.outcome()==event_log::ToolApprovalOutcome::TimedOut)));
    assert!(events.iter().any(|event|matches!(event.payload(),event_log::EventPayload::ToolApprovalDecision(decision) if decision.outcome()==event_log::ToolApprovalOutcome::Cancelled)));
    assert!(endpoint.approvals.list(session_id).unwrap().is_empty());
}

#[tokio::test]
async fn untrusted_peers_cannot_resolve_approvals_or_read_and_mutate_workspaces() {
    let fixture = ModelConfigFixture::new();
    let service = open_master("sqlite::memory:").await.unwrap();
    let endpoint = MasterEndpoint::with_key_store(
        service,
        None,
        Arc::new(FileKeyStore::new(fixture.file("keys"))),
        "master",
        None,
    )
    .unwrap();
    let peer = test_peer_identity();
    let request_id = RequestId::new().unwrap().into_uuid();
    let session_id = SessionId::new().unwrap().into_uuid();
    for command in [
        Command::ListToolApprovals {
            request_id,
            session_id,
        },
        Command::RespondToolApproval {
            request_id,
            session_id,
            approval_id: RequestId::new().unwrap().into_uuid(),
            tool_call_id: "call-1".into(),
            decision: protocol::ToolApprovalResponse::Approve,
        },
        Command::InspectWorkspace {
            request_id,
            session_id,
        },
        Command::CommitWorkspace {
            request_id,
            session_id,
            message: "change".into(),
        },
        Command::ApplyWorkspace {
            request_id,
            session_id,
        },
        Command::ReadWorkspaceArtifact {
            request_id,
            session_id,
            path: "@output".into(),
        },
        Command::CleanupWorkspace {
            request_id,
            session_id,
        },
    ] {
        let error = endpoint.handle_command(command, &peer).await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Pairing);
    }
}
