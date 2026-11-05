use crate::prelude::*;

#[test]
fn approval_decision_storage_is_canonical_and_rejects_invalid_correlation() {
    let request = id_base::RequestId::new().unwrap();
    let decision = crate::ToolApprovalDecision::try_new(
        request,
        "call-1".into(),
        "run_command".into(),
        crate::ToolApprovalOutcome::Denied,
    )
    .unwrap();
    let payload = crate::EventPayload::ToolApprovalDecision(decision.clone());
    assert_eq!(
        crate::EventPayload::from_storage(payload.kind(), payload.body().into()).unwrap(),
        payload
    );
    assert!(
        crate::ToolApprovalDecision::try_new(
            request,
            "bad\ncall".into(),
            "run_command".into(),
            crate::ToolApprovalOutcome::Approved
        )
        .is_err()
    );
    assert!(
        crate::ToolApprovalDecision::try_new(
            id_base::RequestId::from_uuid(id_base::Id::nil()),
            "call-1".into(),
            "run_command".into(),
            crate::ToolApprovalOutcome::Approved
        )
        .is_err()
    );
    assert!(
        crate::EventPayload::from_storage(
            "tool_approval_decision",
            format!("{request}\ncall-1\nrun_command\napproved\nextra")
        )
        .is_err()
    );
    assert!(
        crate::EventPayload::Unknown {
            event_type: "tool_approval_decision".into(),
            data: "forged".into()
        }
        .validate()
        .is_err()
    );
    let approved = crate::ToolApprovalDecision::try_new(
        request,
        "call-1".into(),
        "run_command".into(),
        crate::ToolApprovalOutcome::Approved,
    )
    .unwrap();
    assert_ne!(decision.command_identity(), approved.command_identity());
}

#[test]
fn duplicate_approval_does_not_change_log() {
    let mut log = EventLog::new(SessionId::new().unwrap());
    log.append(
        EventId::new().unwrap(),
        Timestamp::UNIX_EPOCH,
        EventPayload::SessionStarted,
    )
    .unwrap();
    let decision = crate::ToolApprovalDecision::try_new(
        RequestId::new().unwrap(),
        "call-1".into(),
        "run_command".into(),
        crate::ToolApprovalOutcome::Approved,
    )
    .unwrap();
    log.append(
        EventId::new().unwrap(),
        Timestamp::UNIX_EPOCH,
        EventPayload::ToolApprovalDecision(decision.clone()),
    )
    .unwrap();
    assert!(
        log.append(
            EventId::new().unwrap(),
            Timestamp::UNIX_EPOCH,
            EventPayload::ToolApprovalDecision(decision)
        )
        .is_err()
    );
    assert_eq!(log.events().len(), 2);
}
use id_base::{EventId, Id, RequestId, SessionId};
use time_base::Timestamp;

fn assert_send_sync<T: Send + Sync>() {}

fn timestamp() -> Timestamp {
    Timestamp::from_unix_timestamp(1).unwrap()
}

#[test]
fn appends_and_validates_hash_chain() {
    let session_id = SessionId::new().unwrap();
    let mut log = EventLog::new(session_id);
    let first = log
        .append(
            EventId::new().unwrap(),
            timestamp(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let second = log
        .append(
            EventId::new().unwrap(),
            timestamp(),
            EventPayload::Message {
                content: "hello".into(),
            },
        )
        .unwrap();

    assert_eq!(first.sequence(), 1);
    assert_eq!(second.sequence(), 2);
    assert_eq!(second.previous_hash(), Some(first.hash()));
    log.validate().unwrap();
}

#[test]
fn event_hash_round_trips_at_the_domain_boundary() {
    let bytes = [7; 32];
    let hash = EventHash::from(bytes);

    assert_eq!(hash.as_bytes(), &bytes);
    assert_eq!(<EventHash as AsRef<[u8; 32]>>::as_ref(&hash), &bytes);
    assert_eq!(<[u8; 32]>::from(hash), bytes);
    assert_eq!(EventHash::ZERO.as_bytes(), &[0; 32]);
    assert_send_sync::<EventHash>();
}

#[test]
fn event_hash_rejects_non_32_byte_boundaries() {
    let error = EventHash::from_bytes(&[0; 31]).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::InvalidEvent);
}

#[test]
fn detects_hash_breaks() {
    let session_id = SessionId::new().unwrap();
    let mut log = EventLog::new(session_id);
    log.append(
        EventId::new().unwrap(),
        timestamp(),
        EventPayload::SessionStarted,
    )
    .unwrap();
    let mut events = log.events.clone();
    events
        .first_mut()
        .expect("event fixture contains one event")
        .payload = EventPayload::Message {
        content: "tampered".into(),
    };

    let error = EventLog::from_events(session_id, events).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::HashBreak);
}

#[test]
fn canonical_hash_is_session_bound() {
    let session_id = SessionId::from_uuid(
        Id::from_slice(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]).unwrap(),
    );
    let event_id = EventId::from_uuid(
        Id::from_slice(&[
            16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
        ])
        .unwrap(),
    );
    let mut log = EventLog::new(session_id);
    let event = log
        .append(
            event_id,
            Timestamp::from_unix_timestamp(42)
                .unwrap()
                .replace_nanosecond(7)
                .unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();

    assert_eq!(
        event.hash().as_bytes(),
        &[
            142, 238, 195, 73, 252, 46, 162, 116, 91, 20, 40, 112, 11, 143, 137, 96, 98, 194, 118,
            238, 19, 218, 221, 79, 42, 128, 90, 181, 144, 79, 195, 123,
        ]
    );

    let other_session = SessionId::from_uuid(Id::from_slice(&[32; 16]).unwrap());
    let error = LogEvent::from_storage(
        other_session,
        event.sequence(),
        event.event_id(),
        event.occurred_at(),
        event.previous_hash(),
        event.hash(),
        event.payload().clone(),
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::HashBreak);
}

#[test]
fn rejects_invalid_lifecycle_history() {
    let session_id = SessionId::new().unwrap();
    let mut log = EventLog::new(session_id);
    let started = log
        .append(
            EventId::new().unwrap(),
            timestamp(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let completed = log
        .append(
            EventId::new().unwrap(),
            timestamp(),
            EventPayload::SessionCompleted,
        )
        .unwrap();
    let mut duplicate = LogEvent {
        session_id,
        sequence: 3,
        event_id: EventId::new().unwrap(),
        occurred_at: timestamp(),
        previous_hash: Some(completed.hash()),
        hash: EventHash::ZERO,
        payload: EventPayload::SessionCompleted,
    };
    duplicate.hash = duplicate.canonical_hash();

    let error = EventLog::from_events(session_id, vec![started, completed, duplicate]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidLifecycle);
}

#[test]
fn preserves_unknown_payloads_in_the_canonical_log() {
    let session_id = SessionId::new().unwrap();
    let mut log = EventLog::new(session_id);
    let started = log
        .append(
            EventId::new().unwrap(),
            timestamp(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let unknown = log
        .append(
            EventId::new().unwrap(),
            timestamp(),
            EventPayload::Unknown {
                event_type: "future_event".into(),
                data: r#"{"value":1}"#.into(),
            },
        )
        .unwrap();

    assert_eq!(unknown.previous_hash(), Some(started.hash()));
    assert_eq!(
        EventLog::from_events(session_id, log.events().to_vec())
            .unwrap()
            .events(),
        log.events()
    );
}

#[test]
fn rejects_unknown_payloads_that_alias_reserved_kinds_or_exceed_storage_bounds() {
    for event_type in [
        "session_started",
        "message",
        "assistant_response",
        "checkpoint",
        "session_completed",
    ] {
        let error = EventPayload::Unknown {
            event_type: event_type.to_owned(),
            data: String::new(),
        }
        .validate()
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidPayload);
    }

    let empty = EventPayload::Unknown {
        event_type: String::new(),
        data: String::new(),
    }
    .validate()
    .unwrap_err();
    assert_eq!(empty.kind(), ErrorKind::InvalidPayload);

    let oversized_kind = EventPayload::Unknown {
        event_type: "x".repeat(crate::MAX_EVENT_KIND_BYTES + 1),
        data: String::new(),
    }
    .validate()
    .unwrap_err();
    assert_eq!(oversized_kind.kind(), ErrorKind::InvalidPayload);

    let oversized_body = EventPayload::Message {
        content: "x".repeat(crate::MAX_EVENT_BODY_BYTES + 1),
    }
    .validate()
    .unwrap_err();
    assert_eq!(oversized_body.kind(), ErrorKind::InvalidPayload);
}

#[test]
fn assistant_response_is_bounded_correlated_and_storage_round_trips() {
    let request_id = RequestId::new().unwrap();
    let response = AssistantResponse::try_new(request_id, "completed").unwrap();
    assert_eq!(response.request_id(), request_id);
    assert_eq!(response.content(), "completed");
    let payload = EventPayload::AssistantResponse(response);
    let restored = EventPayload::from_storage(payload.kind(), payload.body().to_owned()).unwrap();
    assert_eq!(restored, payload);

    AssistantResponse::try_new(RequestId::from_uuid(id_base::Id::nil()), "x").unwrap_err();
    AssistantResponse::try_new(request_id, "").unwrap_err();
    AssistantResponse::try_new(
        request_id,
        "x".repeat(crate::MAX_ASSISTANT_RESPONSE_CONTENT_BYTES + 1),
    )
    .unwrap_err();
    EventPayload::from_storage("assistant_response", "not-correlated".into()).unwrap_err();
}

#[test]
fn rejects_duplicate_assistant_response_request_ids() {
    let session_id = SessionId::new().unwrap();
    let request_id = RequestId::new().unwrap();
    let started = LogEvent::new(
        session_id,
        1,
        EventId::new().unwrap(),
        timestamp(),
        None,
        EventPayload::SessionStarted,
    )
    .unwrap();
    let first = LogEvent::new(
        session_id,
        2,
        EventId::new().unwrap(),
        timestamp(),
        Some(started.hash()),
        EventPayload::AssistantResponse(AssistantResponse::try_new(request_id, "first").unwrap()),
    )
    .unwrap();
    let duplicate = LogEvent::new(
        session_id,
        3,
        EventId::new().unwrap(),
        timestamp(),
        Some(first.hash()),
        EventPayload::AssistantResponse(AssistantResponse::try_new(request_id, "second").unwrap()),
    )
    .unwrap();
    let error = EventLog::from_events(session_id, vec![started, first, duplicate]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent);
}

#[test]
fn rejects_duplicate_event_identifiers_in_one_history() {
    let session_id = SessionId::new().unwrap();
    let event_id = EventId::new().unwrap();
    let mut log = EventLog::new(session_id);
    log.append(event_id, timestamp(), EventPayload::SessionStarted)
        .unwrap();

    let error = log
        .append(
            event_id,
            timestamp(),
            EventPayload::Message {
                content: "duplicate id".into(),
            },
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent);
    assert_eq!(log.events().len(), 1);
}

#[test]
fn execution_result_round_trips_and_duplicate_correlation_is_rejected() {
    let session_id = SessionId::new().unwrap();
    let request_id = RequestId::new().unwrap();
    let identity = id_base::CommandIdentity::from_bytes([7; 32]);
    let result = ExecutionResult::try_new(
        request_id,
        identity,
        ExecutionOutcome::Exited { code: Some(0) },
        Some([1; 32]),
        Some([2; 32]),
        false,
        true,
    )
    .unwrap();
    let payload = EventPayload::ExecutionResult(result.clone());
    assert_eq!(
        EventPayload::from_storage(payload.kind(), payload.body().to_owned()).unwrap(),
        payload
    );

    let mut log = EventLog::new(session_id);
    log.append(
        EventId::new().unwrap(),
        timestamp(),
        EventPayload::SessionStarted,
    )
    .unwrap();
    log.append(
        EventId::new().unwrap(),
        timestamp(),
        EventPayload::ExecutionResult(result.clone()),
    )
    .unwrap();
    let before = log.events().len();
    let error = log
        .append(
            EventId::new().unwrap(),
            timestamp(),
            EventPayload::ExecutionResult(result),
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent);
    assert_eq!(log.events().len(), before);
}

#[test]
fn model_profile_selection_requires_a_safe_alias_and_round_trips() {
    let payload = EventPayload::ModelProfileSelected {
        profile: "openrouter-main".into(),
    };
    assert_eq!(
        EventPayload::from_storage(payload.kind(), payload.body().to_owned()).unwrap(),
        payload
    );
    assert!(
        EventPayload::ModelProfileSelected {
            profile: "OpenRouter".into(),
        }
        .validate()
        .is_err()
    );
}
