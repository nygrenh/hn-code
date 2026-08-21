use crate::prelude::*;
use event_log::{EventLog, EventPayload, LogEvent};
use id_base::{EventId, ProjectId, SessionId};
use time_base::Timestamp;

#[test]
fn event_hash_reexport_preserves_the_event_log_owner() {
    fn accepts_event_log_hash(_: event_log::EventHash) {}

    accepts_event_log_hash(crate::re_exports::EventHash::ZERO);
}

#[test]
fn restored_session_rejects_duplicate_event_identifiers() {
    let session_id = SessionId::new().unwrap();
    let event_id = EventId::new().unwrap();
    let started = event_log::LogEvent::new(
        session_id,
        1,
        event_id,
        timestamp(1),
        None,
        EventPayload::SessionStarted,
    )
    .unwrap();
    let message = event_log::LogEvent::new(
        session_id,
        2,
        event_id,
        timestamp(2),
        Some(started.hash()),
        EventPayload::Message {
            content: "duplicate".into(),
        },
    )
    .unwrap();
    let error = Session::from_events(
        session_id,
        ProjectId::new().unwrap(),
        timestamp(1),
        vec![started, message],
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEventLog);
}

#[test]
fn restored_session_rejects_duplicate_assistant_response_requests() {
    let session_id = SessionId::new().unwrap();
    let request_id = id_base::RequestId::new().unwrap();
    let started = LogEvent::new(
        session_id,
        1,
        EventId::new().unwrap(),
        timestamp(1),
        None,
        EventPayload::SessionStarted,
    )
    .unwrap();
    let first = LogEvent::new(
        session_id,
        2,
        EventId::new().unwrap(),
        timestamp(2),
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
        timestamp(3),
        Some(first.hash()),
        EventPayload::AssistantResponse(
            event_log::AssistantResponse::try_new(request_id, "second").unwrap(),
        ),
    )
    .unwrap();
    let error = Session::from_events(
        session_id,
        ProjectId::new().unwrap(),
        timestamp(1),
        vec![started, first, duplicate],
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEventLog);
}

fn timestamp(seconds: i64) -> Timestamp {
    Timestamp::from_unix_timestamp(seconds).unwrap()
}

#[test]
fn lifecycle_and_projection_are_event_backed() {
    let mut session = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        timestamp(1),
    )
    .unwrap();
    session.append_message(timestamp(2), "hello").unwrap();
    session
        .create_checkpoint(timestamp(3), "before tool")
        .unwrap();
    session.complete(timestamp(4)).unwrap();

    let snapshot = session.snapshot();
    assert_eq!(snapshot.status(), SessionStatus::Completed);
    assert_eq!(snapshot.event_count(), 4);
    assert_eq!(snapshot.messages(), ["hello"]);
    assert_eq!(snapshot.checkpoints().first().unwrap().sequence(), 3);
}

#[test]
fn model_profile_selection_is_durable_session_state() {
    let mut session = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        timestamp(1),
    )
    .unwrap();
    assert_eq!(session.snapshot().model_profile(), None);
    session
        .select_model_profile(timestamp(2), "openrouter-main")
        .unwrap();
    assert_eq!(session.snapshot().model_profile(), Some("openrouter-main"));
    let restored = Session::from_events(
        session.id(),
        session.project_id(),
        session.created_at(),
        session.events().to_vec(),
    )
    .unwrap();
    assert_eq!(restored.snapshot().model_profile(), Some("openrouter-main"));
}

#[test]
fn completed_session_rejects_new_messages() {
    let mut session = Session::new(
        SessionId::new().unwrap(),
        ProjectId::new().unwrap(),
        timestamp(1),
    )
    .unwrap();
    session.complete(timestamp(2)).unwrap();

    let error = session.append_message(timestamp(3), "nope").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidLifecycle);
}

#[test]
fn rejects_invalid_persisted_event_before_session_use() {
    let session_id = SessionId::new().unwrap();
    let mut source = EventLog::new(session_id);
    source
        .append(
            EventId::new().unwrap(),
            timestamp(1),
            EventPayload::SessionStarted,
        )
        .unwrap();
    let completed = source
        .append(
            EventId::new().unwrap(),
            timestamp(2),
            EventPayload::SessionCompleted,
        )
        .unwrap();
    let error = LogEvent::from_storage(
        session_id,
        3,
        EventId::new().unwrap(),
        timestamp(3),
        Some(completed.hash()),
        event_log::EventHash::ZERO,
        EventPayload::Message {
            content: "late".into(),
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), event_log::ErrorKind::HashBreak);
}
