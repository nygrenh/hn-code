use crate::prelude::*;

#[test]
fn approval_decision_round_trips_and_rejects_wire_forgery() {
    let mut log = event_log::EventLog::new(id_base::SessionId::new().unwrap());
    log.append(
        id_base::EventId::new().unwrap(),
        time_base::Timestamp::UNIX_EPOCH,
        event_log::EventPayload::SessionStarted,
    )
    .unwrap();
    let decision = event_log::ToolApprovalDecision::try_new(
        id_base::RequestId::new().unwrap(),
        "call-1".into(),
        "run_command".into(),
        event_log::ToolApprovalOutcome::Denied,
    )
    .unwrap();
    let event = log
        .append(
            id_base::EventId::new().unwrap(),
            time_base::Timestamp::UNIX_EPOCH,
            event_log::EventPayload::ToolApprovalDecision(decision),
        )
        .unwrap()
        .clone();
    let mut wire = crate::to_wire_event(&event);
    assert_eq!(crate::from_wire_event(&wire).unwrap(), event);
    if let protocol::WireEventPayload::ToolApprovalDecision { outcome, .. } = &mut wire.payload {
        *outcome = protocol::ToolApprovalOutcome::Approved;
    } else {
        panic!("expected approval event");
    }
    assert!(crate::from_wire_event(&wire).is_err());
}
use event_log::{EventLog, EventPayload, LogEvent};
use id_base::{EventId, SessionId};
use time_base::Timestamp;

#[test]
fn event_hash_reexport_preserves_the_event_log_owner() {
    fn accepts_event_log_hash(_: event_log::EventHash) {}

    accepts_event_log_hash(crate::re_exports::EventHash::ZERO);
}

#[test]
fn execution_result_round_trips_through_wire_and_projects() {
    let session_id = SessionId::new().unwrap();
    let request_id = id_base::RequestId::new().unwrap();
    let mut log = event_log::EventLog::new(session_id);
    log.append(
        EventId::new().unwrap(),
        Timestamp::UNIX_EPOCH,
        EventPayload::SessionStarted,
    )
    .unwrap();
    let event = log
        .append(
            EventId::new().unwrap(),
            Timestamp::UNIX_EPOCH,
            EventPayload::ExecutionResult(
                event_log::ExecutionResult::try_new(
                    request_id,
                    id_base::CommandIdentity::from_bytes([9; 32]),
                    event_log::ExecutionOutcome::TimedOut,
                    Some([3; 32]),
                    None,
                    true,
                    false,
                )
                .unwrap(),
            ),
        )
        .unwrap()
        .clone();
    let wire = crate::to_wire_event(&event);
    assert_eq!(crate::from_wire_event(&wire).unwrap(), event);
}

#[test]
fn restored_replica_rejects_duplicate_event_identifiers() {
    let session_id = SessionId::new().unwrap();
    let event_id = EventId::new().unwrap();
    let started = LogEvent::new(
        session_id,
        1,
        event_id,
        Timestamp::from_unix_timestamp(1).unwrap(),
        None,
        EventPayload::SessionStarted,
    )
    .unwrap();
    let message = LogEvent::new(
        session_id,
        2,
        event_id,
        Timestamp::from_unix_timestamp(2).unwrap(),
        Some(started.hash()),
        EventPayload::Message {
            content: "duplicate".into(),
        },
    )
    .unwrap();
    let error = Replica::from_events(session_id, vec![started, message]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent);
}

#[test]
fn restored_replica_rejects_duplicate_assistant_response_requests() {
    let session_id = SessionId::new().unwrap();
    let request_id = id_base::RequestId::new().unwrap();
    let started = LogEvent::new(
        session_id,
        1,
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(1).unwrap(),
        None,
        EventPayload::SessionStarted,
    )
    .unwrap();
    let first = LogEvent::new(
        session_id,
        2,
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(2).unwrap(),
        Some(started.hash()),
        EventPayload::AssistantResponse(
            event_log::AssistantResponse::try_new(request_id, "first").unwrap(),
        ),
    )
    .unwrap();
    let duplicate = LogEvent::new(
        session_id,
        3,
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(3).unwrap(),
        Some(first.hash()),
        EventPayload::AssistantResponse(
            event_log::AssistantResponse::try_new(request_id, "second").unwrap(),
        ),
    )
    .unwrap();
    let error = Replica::from_events(session_id, vec![started, first, duplicate]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent);
}

#[test]
fn validates_events_and_updates_projection() {
    let session_id = SessionId::new().unwrap();
    let mut source = EventLog::new(session_id);
    let started = source
        .append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let message = source
        .append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::Message {
                content: "hello".into(),
            },
        )
        .unwrap();
    let mut replica = Replica::new(session_id);
    assert!(replica.apply(started.clone()).unwrap());
    assert!(replica.apply(message.clone()).unwrap());
    assert!(!replica.apply(message).unwrap());
    assert_eq!(replica.snapshot().messages(), ["hello"]);
    assert_eq!(replica.snapshot().last_sequence(), 2);
}

#[test]
fn assistant_response_round_trips_and_projects() {
    let session_id = SessionId::new().unwrap();
    let request_id = id_base::RequestId::new().unwrap();
    let mut log = EventLog::new(session_id);
    log.append(
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(1).unwrap(),
        EventPayload::SessionStarted,
    )
    .unwrap();
    log.append(
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(2).unwrap(),
        EventPayload::AssistantResponse(
            event_log::AssistantResponse::try_new(request_id, "world").unwrap(),
        ),
    )
    .unwrap();
    let event = log.events().get(1).unwrap();
    let wire = crate::to_wire_event(event);
    assert_eq!(crate::from_wire_event(&wire).unwrap(), *event);
    let replica = Replica::from_events(session_id, log.events().to_vec()).unwrap();
    let responses = replica.snapshot().assistant_responses().to_vec();
    assert_eq!(responses.len(), 1);
    let response = responses.first().expect("assistant response is projected");
    assert_eq!(response.request_id(), request_id);
    assert_eq!(response.content(), "world");
}

#[test]
fn rejects_message_first_history() {
    let session_id = SessionId::new().unwrap();
    let event = LogEvent::new(
        session_id,
        1,
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(1).unwrap(),
        None,
        EventPayload::Message {
            content: "message before start".into(),
        },
    )
    .unwrap();

    let error = Replica::from_events(session_id, vec![event]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent);
}

#[test]
fn rejects_events_after_completion_and_duplicate_completion() {
    let session_id = SessionId::new().unwrap();
    let mut source = EventLog::new(session_id);
    let started = source
        .append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let completed = source
        .append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::SessionCompleted,
        )
        .unwrap();
    let after_completion = LogEvent::new(
        session_id,
        3,
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(3).unwrap(),
        Some(completed.hash()),
        EventPayload::Message {
            content: "too late".into(),
        },
    )
    .unwrap();
    Replica::from_events(
        session_id,
        vec![started.clone(), completed.clone(), after_completion],
    )
    .unwrap_err();

    let duplicate_completion = LogEvent::new(
        session_id,
        3,
        EventId::new().unwrap(),
        Timestamp::from_unix_timestamp(3).unwrap(),
        Some(completed.hash()),
        EventPayload::SessionCompleted,
    )
    .unwrap();
    Replica::from_events(session_id, vec![started, completed, duplicate_completion]).unwrap_err();
}

#[test]
fn round_trips_unknown_wire_events() {
    let session_id = SessionId::new().unwrap();
    let mut log = EventLog::new(session_id);
    let started = log
        .append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let unknown = log
        .append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::Unknown {
                event_type: "FutureEvent".into(),
                data: r#"{"value":1}"#.into(),
            },
        )
        .unwrap();
    let mut replica = Replica::from_events(session_id, vec![started.clone()]).unwrap();
    assert!(replica.apply(unknown.clone()).unwrap());
    assert_eq!(replica.events(), log.events());

    let error = Replica::new(session_id)
        .apply_wire_event(&crate::to_wire_event(&unknown))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent);
}

#[test]
fn model_profile_selection_converges_in_replica_projection() {
    let session_id = SessionId::new().unwrap();
    let mut log = EventLog::new(session_id);
    let started = log
        .append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let selected = log
        .append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::ModelProfileSelected {
                profile: "openrouter-main".into(),
            },
        )
        .unwrap();
    let replica = Replica::from_events(session_id, vec![started, selected]).unwrap();
    assert_eq!(replica.snapshot().model_profile(), Some("openrouter-main"));
}
