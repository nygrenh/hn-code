use crate::prelude::*;
use event_log::{EventLog, EventPayload, LogEvent};
use id_base::{EventId, ProjectId, SessionId};
use time_base::Timestamp;

#[test]
fn event_hash_reexport_preserves_the_event_log_owner() {
    fn accepts_event_log_hash(_: event_log::EventHash) {}

    accepts_event_log_hash(crate::re_exports::EventHash::ZERO);
}

fn timestamp(seconds: i64) -> Timestamp {
    Timestamp::from_unix_timestamp(seconds).unwrap()
}

#[test]
fn lifecycle_and_projection_are_event_backed() {
    let mut session = Session::new(SessionId::new(), ProjectId::new(), timestamp(1)).unwrap();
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
fn completed_session_rejects_new_messages() {
    let mut session = Session::new(SessionId::new(), ProjectId::new(), timestamp(1)).unwrap();
    session.complete(timestamp(2)).unwrap();

    let error = session.append_message(timestamp(3), "nope").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidLifecycle);
}

#[test]
fn rejects_invalid_persisted_event_before_session_use() {
    let session_id = SessionId::new();
    let mut source = EventLog::new(session_id);
    source
        .append(EventId::new(), timestamp(1), EventPayload::SessionStarted)
        .unwrap();
    let completed = source
        .append(EventId::new(), timestamp(2), EventPayload::SessionCompleted)
        .unwrap();
    let error = LogEvent::from_storage(
        session_id,
        3,
        EventId::new(),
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
