use crate::{ErrorKind, Session, SessionStatus};
use event_log::{EventLog, EventPayload, LogEvent};
use id_base::Id;
use time_base::Timestamp;

fn timestamp(seconds: i64) -> Timestamp {
    Timestamp::from_unix_timestamp(seconds).unwrap()
}

#[test]
fn lifecycle_and_projection_are_event_backed() {
    let mut session = Session::new(Id::new_v4(), Id::new_v4(), timestamp(1)).unwrap();
    session.append_message(timestamp(2), "hello").unwrap();
    session
        .create_checkpoint(timestamp(3), "before tool")
        .unwrap();
    session.complete(timestamp(4)).unwrap();

    let snapshot = session.snapshot();
    assert_eq!(snapshot.status, SessionStatus::Completed);
    assert_eq!(snapshot.event_count, 4);
    assert_eq!(snapshot.messages, vec!["hello"]);
    assert_eq!(snapshot.checkpoints[0].sequence, 3);
}

#[test]
fn completed_session_rejects_new_messages() {
    let mut session = Session::new(Id::new_v4(), Id::new_v4(), timestamp(1)).unwrap();
    session.complete(timestamp(2)).unwrap();

    let error = session.append_message(timestamp(3), "nope").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidLifecycle);
}

#[test]
fn replay_rejects_events_after_completion() {
    let session_id = Id::new_v4();
    let project_id = Id::new_v4();
    let mut source = EventLog::new(session_id);
    source
        .append(Id::new_v4(), timestamp(1), EventPayload::SessionStarted)
        .unwrap();
    let completed = source
        .append(Id::new_v4(), timestamp(2), EventPayload::SessionCompleted)
        .unwrap();
    let mut late = LogEvent::from_storage(
        session_id,
        3,
        Id::new_v4(),
        timestamp(3),
        Some(completed.hash()),
        event_log::EventHash::ZERO,
        EventPayload::Message {
            content: "late".into(),
        },
    );
    late = LogEvent::from_storage(
        late.session_id(),
        late.sequence(),
        late.event_id(),
        late.occurred_at(),
        late.previous_hash(),
        late.canonical_hash(),
        late.payload().clone(),
    );
    let error = Session::from_events(
        session_id,
        project_id,
        timestamp(1),
        vec![source.events()[0].clone(), completed, late],
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEventLog);
}
