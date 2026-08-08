#![forbid(unsafe_code)]

use base::BoxFuture;
use domain::ProjectId;
use event_log::{EventLog, EventPayload, LogEvent};
use id_base::Id;
use time_base::Timestamp;

error_base::define_error!(
    Error,
    ErrorKind,
    session_err {
        InvalidLifecycle,
        InvalidEventLog
    }
);

pub type SessionId = Id;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionStatus {
    Active,
    Completed,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Completed => "completed",
        }
    }
}

impl std::str::FromStr for SessionStatus {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "active" => Ok(Self::Active),
            "completed" => Ok(Self::Completed),
            _ => Err(session_err!(
                InvalidLifecycle,
                format!("unknown session status: {value}"),
            )),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    pub sequence: u64,
    pub label: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSnapshot {
    pub id: SessionId,
    pub project_id: ProjectId,
    pub created_at: Timestamp,
    pub status: SessionStatus,
    pub event_count: usize,
    pub last_sequence: u64,
    pub messages: Vec<String>,
    pub checkpoints: Vec<Checkpoint>,
}

#[derive(Clone, Debug)]
pub struct Session {
    id: SessionId,
    project_id: ProjectId,
    created_at: Timestamp,
    status: SessionStatus,
    log: EventLog,
    messages: Vec<String>,
    checkpoints: Vec<Checkpoint>,
}

#[derive(Clone, Debug)]
pub struct EventInput {
    pub event_id: Id,
    pub occurred_at: Timestamp,
    pub payload: EventPayload,
}

impl EventInput {
    pub fn new(occurred_at: Timestamp, payload: EventPayload) -> Self {
        Self {
            event_id: Id::new_v4(),
            occurred_at,
            payload,
        }
    }
}

pub trait SessionRepository: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    fn create<'a>(&'a self, session: Session) -> BoxFuture<'a, Result<(), Self::Error>>;

    fn load<'a>(
        &'a self,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<Option<Session>, Self::Error>>;

    fn append<'a>(
        &'a self,
        session_id: SessionId,
        input: EventInput,
    ) -> BoxFuture<'a, Result<Session, Self::Error>>;
}

impl Session {
    pub fn new(id: SessionId, project_id: ProjectId, created_at: Timestamp) -> Result<Self, Error> {
        let mut session = Self {
            id,
            project_id,
            created_at,
            status: SessionStatus::Active,
            log: EventLog::new(id),
            messages: Vec::new(),
            checkpoints: Vec::new(),
        };
        session.append_internal(EventInput::new(created_at, EventPayload::SessionStarted))?;
        Ok(session)
    }

    pub fn from_events(
        id: SessionId,
        project_id: ProjectId,
        created_at: Timestamp,
        events: Vec<LogEvent>,
    ) -> Result<Self, Error> {
        if !matches!(
            events.first().map(LogEvent::payload),
            Some(EventPayload::SessionStarted)
        ) {
            return Err(session_err!(
                InvalidLifecycle,
                "a persisted session must begin with session-started",
            ));
        }
        let log = EventLog::from_events(id, events).map_err(|error| {
            session_err!(
                InvalidEventLog,
                "session event log failed validation",
                error,
            )
        })?;
        let mut session = Self {
            id,
            project_id,
            created_at,
            status: SessionStatus::Active,
            log,
            messages: Vec::new(),
            checkpoints: Vec::new(),
        };
        let events = session.log.events().to_vec();
        for event in events {
            session.apply_projection(&event)?;
        }
        Ok(session)
    }

    pub fn id(&self) -> SessionId {
        self.id
    }

    pub fn project_id(&self) -> ProjectId {
        self.project_id
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub fn status(&self) -> SessionStatus {
        self.status
    }

    pub fn events(&self) -> &[LogEvent] {
        self.log.events()
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            id: self.id,
            project_id: self.project_id,
            created_at: self.created_at,
            status: self.status,
            event_count: self.log.events().len(),
            last_sequence: self.log.events().last().map_or(0, LogEvent::sequence),
            messages: self.messages.clone(),
            checkpoints: self.checkpoints.clone(),
        }
    }

    pub fn append_message(
        &mut self,
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<LogEvent, Error> {
        self.append(EventInput::new(
            occurred_at,
            EventPayload::Message {
                content: content.into(),
            },
        ))
    }

    pub fn create_checkpoint(
        &mut self,
        occurred_at: Timestamp,
        label: impl Into<String>,
    ) -> Result<LogEvent, Error> {
        self.append(EventInput::new(
            occurred_at,
            EventPayload::Checkpoint {
                label: label.into(),
            },
        ))
    }

    pub fn complete(&mut self, occurred_at: Timestamp) -> Result<LogEvent, Error> {
        self.append(EventInput::new(occurred_at, EventPayload::SessionCompleted))
    }

    pub fn append(&mut self, input: EventInput) -> Result<LogEvent, Error> {
        self.append_internal(input)
    }

    fn append_internal(&mut self, input: EventInput) -> Result<LogEvent, Error> {
        match &input.payload {
            EventPayload::SessionStarted if !self.events().is_empty() => {
                return Err(session_err!(
                    InvalidLifecycle,
                    "a session can only be started once",
                ));
            }
            EventPayload::SessionStarted => {}
            EventPayload::SessionCompleted if self.status == SessionStatus::Completed => {
                return Err(session_err!(
                    InvalidLifecycle,
                    "a completed session cannot be completed again",
                ));
            }
            _ if self.status == SessionStatus::Completed => {
                return Err(session_err!(
                    InvalidLifecycle,
                    "a completed session cannot accept events",
                ));
            }
            _ => {}
        }

        let event = self
            .log
            .append(input.event_id, input.occurred_at, input.payload)
            .map_err(|error| {
                session_err!(InvalidEventLog, "failed to append session event", error,)
            })?;
        self.apply_projection(&event)?;
        Ok(event)
    }

    fn apply_projection(&mut self, event: &LogEvent) -> Result<(), Error> {
        match event.payload() {
            EventPayload::SessionStarted => {
                if event.sequence() != 1 || self.status != SessionStatus::Active {
                    return Err(session_err!(
                        InvalidLifecycle,
                        "invalid session-started event",
                    ));
                }
            }
            EventPayload::Message { content } => self.messages.push(content.clone()),
            EventPayload::Checkpoint { label } => self.checkpoints.push(Checkpoint {
                sequence: event.sequence(),
                label: label.clone(),
            }),
            EventPayload::SessionCompleted => self.status = SessionStatus::Completed,
        }
        Ok(())
    }
}

pub mod prelude {
    pub use crate::{
        Checkpoint, Error, ErrorKind, EventInput, Session, SessionRepository, SessionSnapshot,
        SessionStatus,
    };
}

pub mod re_exports {
    pub use domain::ProjectId;
    pub use event_log::{EventHash, EventPayload, LogEvent};
    pub use id_base::Id;
    pub use time_base::Timestamp;
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
