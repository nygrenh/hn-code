use crate::{
    Checkpoint, Error, ErrorKind, EventInput, Session, SessionId, SessionSnapshot, SessionStatus,
};
use domain::ProjectId;
use event_log::{EventLog, EventPayload, LogEvent};
use time_base::Timestamp;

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
            EventPayload::Unknown { .. } => {}
        }
        Ok(())
    }
}
