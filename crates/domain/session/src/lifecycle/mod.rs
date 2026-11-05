use crate::prelude::*;
use domain::ProjectId;
use event_log::{EventLog, EventPayload, LogEvent};
use time_base::Timestamp;

impl Session {
    /// Creates a new active session and appends its initial start event.
    ///
    /// # Errors
    ///
    /// Returns an entropy error when the initial event identifier cannot be
    /// generated, or a lifecycle/event-log error if the initial event cannot
    /// be established.
    /// This is a pure in-memory construction; no session is returned or
    /// external state changed on error.
    ///
    /// # Panics
    ///
    /// This method does not panic for any identifier, project, timestamp, or
    /// initial event value.
    pub fn new(id: SessionId, project_id: ProjectId, created_at: Timestamp) -> Result<Self, Error> {
        let mut session = Self {
            id,
            project_id,
            created_at,
            status: SessionStatus::Active,
            log: EventLog::new(id),
            messages: Vec::new(),
            assistant_responses: Vec::new(),
            checkpoints: Vec::new(),
            model_profile: None,
        };
        session.append_internal(EventInput::new(created_at, EventPayload::SessionStarted)?)?;
        Ok(session)
    }

    /// Restores a session from a complete validated event history.
    ///
    /// # Errors
    ///
    /// Returns an invalid-lifecycle or invalid-event-log error and does not
    /// expose a partially projected session.
    /// The supplied history is consumed only into a fully validated session;
    /// this operation performs no I/O or blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for an empty, malformed, or invalid event
    /// history.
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
            assistant_responses: Vec::new(),
            checkpoints: Vec::new(),
            model_profile: None,
        };
        let events = session.log.events().to_vec();
        for event in events {
            session.apply_projection(&event)?;
        }
        Ok(session)
    }

    /// Returns the session identifier.
    pub fn id(&self) -> SessionId {
        self.id
    }

    /// Returns the owning project identifier.
    pub fn project_id(&self) -> ProjectId {
        self.project_id
    }

    /// Returns the creation timestamp.
    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// Returns the current lifecycle status.
    pub fn status(&self) -> SessionStatus {
        self.status
    }

    /// Borrows the validated event history.
    pub fn events(&self) -> &[LogEvent] {
        self.log.events()
    }

    /// Builds a read-only projection of this session.
    pub fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            id: self.id,
            project_id: self.project_id,
            created_at: self.created_at,
            status: self.status,
            event_count: self.log.events().len(),
            last_sequence: self.log.events().last().map_or(0, LogEvent::sequence),
            messages: self.messages.clone(),
            assistant_responses: self.assistant_responses.clone(),
            checkpoints: self.checkpoints.clone(),
            model_profile: self.model_profile.clone(),
        }
    }

    /// Appends a message event.
    ///
    /// # Errors
    ///
    /// Returns an entropy, lifecycle, or event-log error and leaves the session unchanged.
    /// The append is an in-memory domain operation and performs no I/O or
    /// blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid content or lifecycle state.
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
        )?)
    }

    /// Appends a checkpoint event.
    ///
    /// # Errors
    ///
    /// Returns an entropy, lifecycle, or event-log error and leaves the session unchanged.
    /// The append is an in-memory domain operation and performs no I/O or
    /// blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid labels or lifecycle state.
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
        )?)
    }

    /// Durably selects a configured model profile for subsequent turns.
    pub fn select_model_profile(
        &mut self,
        occurred_at: Timestamp,
        profile: impl Into<String>,
    ) -> Result<LogEvent, Error> {
        let profile = profile.into();
        if profile.is_empty() {
            return Err(session_err!(InvalidLifecycle, "model profile is empty"));
        }
        self.append(EventInput::new(
            occurred_at,
            EventPayload::ModelProfileSelected { profile },
        )?)
    }

    /// Completes the session.
    ///
    /// # Errors
    ///
    /// Returns an entropy, invalid-lifecycle, or event-log error and leaves
    /// the session unchanged.
    /// This is an in-memory operation with no external side effect, I/O, or
    /// blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic when the session is already complete or for
    /// any timestamp.
    pub fn complete(&mut self, occurred_at: Timestamp) -> Result<LogEvent, Error> {
        self.append(EventInput::new(
            occurred_at,
            EventPayload::SessionCompleted,
        )?)
    }

    /// Appends a caller-supplied event input.
    ///
    /// # Errors
    ///
    /// Returns a lifecycle or event-log error and leaves the session unchanged.
    /// The domain state is changed only after the event and projection validate;
    /// no external state is touched and the operation does not block.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid input or lifecycle state.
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
            EventPayload::AssistantResponse(response) => {
                self.assistant_responses.push(response.clone());
            }
            EventPayload::ExecutionResult(_) => {}
            EventPayload::ToolApprovalDecision(_) => {}
            EventPayload::Checkpoint { label } => {
                self.checkpoints
                    .push(
                        Checkpoint::new(event.sequence(), label.clone()).map_err(|error| {
                            session_err!(InvalidLifecycle, "invalid checkpoint projection", error,)
                        })?,
                    )
            }
            EventPayload::ModelProfileSelected { profile } => {
                if profile.is_empty() {
                    return Err(session_err!(InvalidLifecycle, "model profile is empty"));
                }
                self.model_profile = Some(profile.clone());
            }
            EventPayload::SessionCompleted => self.status = SessionStatus::Completed,
            EventPayload::Unknown { .. } => {}
        }
        Ok(())
    }
}
