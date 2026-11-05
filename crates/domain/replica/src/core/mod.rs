use crate::prelude::*;
use crate::wire::from_wire_event;
use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::SessionId;
use protocol::WireEvent;
impl Replica {
    /// Creates an empty active replica for a session.
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            log: EventLog::new(session_id),
            status: ReplicaStatus::Active,
            messages: Vec::new(),
            assistant_responses: Vec::new(),
            checkpoints: Vec::new(),
            model_profile: None,
        }
    }

    /// Restores a replica from a complete validated history.
    ///
    /// # Errors
    ///
    /// Returns a semantic event or projection error and does not expose a
    /// partially projected replica.
    /// This is a pure in-memory restoration and performs no I/O or blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for an empty, malformed, or invalid event
    /// history.
    pub fn from_events(session_id: SessionId, events: Vec<LogEvent>) -> Result<Self, Error> {
        let log = EventLog::from_events(session_id, events).map_err(event_error)?;
        let mut replica = Self {
            session_id,
            log,
            status: ReplicaStatus::Active,
            messages: Vec::new(),
            assistant_responses: Vec::new(),
            checkpoints: Vec::new(),
            model_profile: None,
        };
        for event in replica.log.events().to_vec() {
            replica.apply_projection(&event)?;
        }
        Ok(replica)
    }

    /// Loads and validates a replica through an open store port.
    ///
    /// The borrowed store may be a trait object; no `Sized` bound is required.
    ///
    /// # Errors
    ///
    /// Returns the source-preserving store or event validation error.
    ///
    /// The caller owns the deadline and cancellation policy. Dropping this
    /// future cancels the store read; no replica is returned and no local
    /// replica state is partially committed. The store owns its transaction,
    /// connection, and cleanup guarantees through [`ReplicaStore`]. Events
    /// are validated in ascending sequence order before the replica is
    /// exposed. This method does not block an executor thread or detach work;
    /// concrete stores must preserve those guarantees at their boundary.
    ///
    /// # Panics
    ///
    /// This method does not panic for a missing or mismatched session,
    /// malformed persisted data, store failure, deadline expiry, or
    /// cancellation.
    pub async fn load<S: ReplicaStore + ?Sized>(
        store: &S,
        session_id: SessionId,
    ) -> Result<Self, Error> {
        let events = store.load(session_id).await.map_err(store_error)?;
        Self::from_events(session_id, events)
    }

    /// Returns the session identifier.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Borrows the validated event history.
    pub fn events(&self) -> &[LogEvent] {
        self.log.events()
    }

    /// Returns the last event hash.
    pub fn last_hash(&self) -> Option<EventHash> {
        self.log.last_hash()
    }

    /// Builds a read-only projection of this replica.
    pub fn snapshot(&self) -> ReplicaSnapshot {
        ReplicaSnapshot {
            session_id: self.session_id,
            status: self.status,
            event_count: self.events().len(),
            last_sequence: self.events().last().map_or(0, LogEvent::sequence),
            messages: self.messages.clone(),
            assistant_responses: self.assistant_responses.clone(),
            checkpoints: self.checkpoints.clone(),
            model_profile: self.model_profile.clone(),
        }
    }

    /// Applies one validated event atomically to the in-memory projection.
    ///
    /// # Errors
    ///
    /// Returns an event or projection error and leaves the replica unchanged.
    /// The candidate projection is committed only after event and projection
    /// validation succeeds; this is an in-memory operation with no I/O or
    /// blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for a wrong-session, out-of-order,
    /// duplicate, or malformed event.
    pub fn apply(&mut self, event: LogEvent) -> Result<bool, Error> {
        let mut next = self.clone();
        let applied = next
            .log
            .append_verified(event.clone())
            .map_err(event_error)?;
        if !applied {
            return Ok(false);
        }
        next.apply_projection(&event)?;
        *self = next;
        Ok(true)
    }

    /// Converts and applies one wire event at the protocol/domain boundary.
    ///
    /// # Errors
    ///
    /// Rejects malformed, unknown, or hash-inconsistent wire events without
    /// advancing the replica.
    /// The replica is unchanged on error and this conversion performs no I/O
    /// or blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed, unknown, or
    /// hash-inconsistent wire input.
    pub fn apply_wire_event(&mut self, event: &WireEvent) -> Result<bool, Error> {
        if let protocol::WireEventPayload::Unknown { event_type, .. } = &event.payload {
            return Err(replica_err!(
                InvalidEvent,
                format!("unknown wire event requires sync validation: {event_type}"),
            ));
        }
        self.apply(from_wire_event(event)?)
    }

    /// Returns sequence/hash pairs for an explicit sync-boundary conversion.
    pub fn history_cursor(&self) -> impl Iterator<Item = (u64, EventHash)> + '_ {
        self.events()
            .iter()
            .map(|event| (event.sequence(), event.hash()))
    }

    fn apply_projection(&mut self, event: &LogEvent) -> Result<(), Error> {
        match event.payload() {
            EventPayload::SessionStarted => {
                if event.sequence() != 1
                    || !self.events().first().is_some_and(|first| first == event)
                {
                    return Err(replica_err!(
                        InvalidProjection,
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
            EventPayload::Checkpoint { label } => self
                .checkpoints
                .push(Checkpoint::new(event.sequence(), label.clone())),
            EventPayload::ModelProfileSelected { profile } => {
                if profile.is_empty() {
                    return Err(replica_err!(InvalidEvent, "model profile is empty"));
                }
                self.model_profile = Some(profile.clone());
            }
            EventPayload::SessionCompleted => self.status = ReplicaStatus::Completed,
            EventPayload::Unknown { .. } => {}
        }
        if self.status == ReplicaStatus::Completed
            && !matches!(event.payload(), EventPayload::SessionCompleted)
        {
            return Err(replica_err!(
                InvalidProjection,
                "event follows session completion",
            ));
        }
        Ok(())
    }
}

fn event_error(error: event_log::Error) -> Error {
    replica_err!(InvalidEvent, "replica event failed validation", error,)
}

fn store_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    replica_err!(Store, "replica store operation failed", error,)
}
