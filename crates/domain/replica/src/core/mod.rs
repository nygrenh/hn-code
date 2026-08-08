use crate::wire::from_wire_event;
use crate::{Checkpoint, Error, ErrorKind, Replica, ReplicaSnapshot, ReplicaStatus, ReplicaStore};
use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::Id;
use protocol::WireEvent;
impl Replica {
    pub fn new(session_id: Id) -> Self {
        Self {
            session_id,
            log: EventLog::new(session_id),
            status: ReplicaStatus::Active,
            messages: Vec::new(),
            checkpoints: Vec::new(),
        }
    }

    pub fn from_events(session_id: Id, events: Vec<LogEvent>) -> Result<Self, Error> {
        let log = EventLog::from_events(session_id, events).map_err(event_error)?;
        let mut replica = Self {
            session_id,
            log,
            status: ReplicaStatus::Active,
            messages: Vec::new(),
            checkpoints: Vec::new(),
        };
        for event in replica.log.events().to_vec() {
            replica.apply_projection(&event)?;
        }
        Ok(replica)
    }

    pub async fn load<S: ReplicaStore>(store: &S, session_id: Id) -> Result<Self, Error> {
        let events = store.load(session_id).await.map_err(store_error)?;
        Self::from_events(session_id, events)
    }

    pub fn session_id(&self) -> Id {
        self.session_id
    }

    pub fn events(&self) -> &[LogEvent] {
        self.log.events()
    }

    pub fn last_hash(&self) -> Option<EventHash> {
        self.log.last_hash()
    }

    pub fn snapshot(&self) -> ReplicaSnapshot {
        ReplicaSnapshot {
            session_id: self.session_id,
            status: self.status,
            event_count: self.events().len(),
            last_sequence: self.events().last().map_or(0, LogEvent::sequence),
            messages: self.messages.clone(),
            checkpoints: self.checkpoints.clone(),
        }
    }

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

    pub fn apply_wire_event(&mut self, event: &WireEvent) -> Result<bool, Error> {
        if let protocol::WireEventPayload::Unknown { event_type, .. } = &event.payload {
            return Err(replica_err!(
                InvalidEvent,
                format!("unknown wire event requires sync validation: {event_type}"),
            ));
        }
        self.apply(from_wire_event(event)?)
    }

    pub fn history_cursor(&self) -> impl Iterator<Item = (u64, [u8; 32])> + '_ {
        self.events()
            .iter()
            .map(|event| (event.sequence(), *event.hash().as_bytes()))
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
            EventPayload::Checkpoint { label } => self.checkpoints.push(Checkpoint {
                sequence: event.sequence(),
                label: label.clone(),
            }),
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
