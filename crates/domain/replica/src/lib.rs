#![forbid(unsafe_code)]

use base::BoxFuture;
use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::Id;
use protocol::{WireEvent, WireEventPayload};

error_base::define_error!(
    Error,
    ErrorKind,
    replica_err {
        InvalidEvent,
        InvalidProjection,
        Store
    }
);

pub trait ReplicaStore: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    fn load<'a>(&'a self, session_id: Id) -> BoxFuture<'a, Result<Vec<LogEvent>, Self::Error>>;

    fn append<'a>(
        &'a self,
        session_id: Id,
        events: Vec<LogEvent>,
    ) -> BoxFuture<'a, Result<(), Self::Error>>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplicaStatus {
    Active,
    Completed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    pub sequence: u64,
    pub label: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplicaSnapshot {
    pub session_id: Id,
    pub status: ReplicaStatus,
    pub event_count: usize,
    pub last_sequence: u64,
    pub messages: Vec<String>,
    pub checkpoints: Vec<Checkpoint>,
}

#[derive(Clone, Debug)]
pub struct Replica {
    session_id: Id,
    log: EventLog,
    status: ReplicaStatus,
    messages: Vec<String>,
    checkpoints: Vec<Checkpoint>,
}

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

pub fn from_wire_event(event: &WireEvent) -> Result<LogEvent, Error> {
    let payload = match &event.payload {
        WireEventPayload::SessionStarted => EventPayload::SessionStarted,
        WireEventPayload::Message { content } => EventPayload::Message {
            content: content.clone(),
        },
        WireEventPayload::Checkpoint { label } => EventPayload::Checkpoint {
            label: label.clone(),
        },
        WireEventPayload::SessionCompleted => EventPayload::SessionCompleted,
        WireEventPayload::Unknown { event_type, .. } => {
            return Err(replica_err!(
                InvalidEvent,
                format!("unknown wire event payload: {event_type}"),
            ));
        }
    };
    let occurred_at = event
        .occurred_at
        .to_timestamp()
        .map_err(|error| replica_err!(InvalidEvent, "wire event timestamp is invalid", error,))?;
    let previous_hash = event
        .previous_hash
        .map(|bytes| EventHash::from_bytes(&bytes))
        .transpose()
        .map_err(event_error)?;
    let hash = EventHash::from_bytes(&event.hash).map_err(event_error)?;
    Ok(LogEvent::from_storage(
        event.session_id,
        event.sequence,
        event.event_id,
        occurred_at,
        previous_hash,
        hash,
        payload,
    ))
}

pub fn to_wire_event(event: &LogEvent) -> WireEvent {
    let payload = match event.payload() {
        EventPayload::SessionStarted => WireEventPayload::SessionStarted,
        EventPayload::Message { content } => WireEventPayload::Message {
            content: content.clone(),
        },
        EventPayload::Checkpoint { label } => WireEventPayload::Checkpoint {
            label: label.clone(),
        },
        EventPayload::SessionCompleted => WireEventPayload::SessionCompleted,
    };
    WireEvent {
        session_id: event.session_id(),
        sequence: event.sequence(),
        event_id: event.event_id(),
        occurred_at: protocol::WireTimestamp::from_timestamp(event.occurred_at()),
        previous_hash: event.previous_hash().map(|hash| *hash.as_bytes()),
        hash: *event.hash().as_bytes(),
        payload,
    }
}

fn event_error(error: event_log::Error) -> Error {
    replica_err!(InvalidEvent, "replica event failed validation", error,)
}

fn store_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    replica_err!(Store, "replica store operation failed", error,)
}

pub mod prelude {
    pub use crate::{
        Checkpoint, Error, ErrorKind, Replica, ReplicaSnapshot, ReplicaStatus, ReplicaStore,
    };
}

pub mod re_exports {
    pub use event_log::{EventHash, EventPayload, LogEvent};
    pub use id_base::Id;
    pub use protocol::{WireEvent, WireEventPayload};
    pub use time_base::Timestamp;
}

#[cfg(test)]
mod tests {
    use super::*;
    use time_base::Timestamp;

    #[test]
    fn validates_events_and_updates_projection() {
        let session_id = Id::new_v4();
        let mut source = EventLog::new(session_id);
        let started = source
            .append(
                Id::new_v4(),
                Timestamp::from_unix_timestamp(1).unwrap(),
                EventPayload::SessionStarted,
            )
            .unwrap();
        let message = source
            .append(
                Id::new_v4(),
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
        assert_eq!(replica.snapshot().messages, vec!["hello"]);
        assert_eq!(replica.snapshot().last_sequence, 2);
    }

    #[test]
    fn rejects_message_first_history() {
        let session_id = Id::new_v4();
        let mut event = LogEvent::from_storage(
            session_id,
            1,
            Id::new_v4(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            None,
            EventHash::ZERO,
            EventPayload::Message {
                content: "message before start".into(),
            },
        );
        event = LogEvent::from_storage(
            event.session_id(),
            event.sequence(),
            event.event_id(),
            event.occurred_at(),
            event.previous_hash(),
            event.canonical_hash(),
            event.payload().clone(),
        );

        let error = Replica::from_events(session_id, vec![event]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidEvent);
    }

    #[test]
    fn rejects_events_after_completion_and_duplicate_completion() {
        let session_id = Id::new_v4();
        let mut source = EventLog::new(session_id);
        let started = source
            .append(
                Id::new_v4(),
                Timestamp::from_unix_timestamp(1).unwrap(),
                EventPayload::SessionStarted,
            )
            .unwrap();
        let completed = source
            .append(
                Id::new_v4(),
                Timestamp::from_unix_timestamp(2).unwrap(),
                EventPayload::SessionCompleted,
            )
            .unwrap();
        let mut after_completion = LogEvent::from_storage(
            session_id,
            3,
            Id::new_v4(),
            Timestamp::from_unix_timestamp(3).unwrap(),
            Some(completed.hash()),
            EventHash::ZERO,
            EventPayload::Message {
                content: "too late".into(),
            },
        );
        after_completion = LogEvent::from_storage(
            after_completion.session_id(),
            after_completion.sequence(),
            after_completion.event_id(),
            after_completion.occurred_at(),
            after_completion.previous_hash(),
            after_completion.canonical_hash(),
            after_completion.payload().clone(),
        );
        assert!(
            Replica::from_events(
                session_id,
                vec![started.clone(), completed.clone(), after_completion]
            )
            .is_err()
        );

        let mut duplicate_completion = LogEvent::from_storage(
            session_id,
            3,
            Id::new_v4(),
            Timestamp::from_unix_timestamp(3).unwrap(),
            Some(completed.hash()),
            EventHash::ZERO,
            EventPayload::SessionCompleted,
        );
        duplicate_completion = LogEvent::from_storage(
            duplicate_completion.session_id(),
            duplicate_completion.sequence(),
            duplicate_completion.event_id(),
            duplicate_completion.occurred_at(),
            duplicate_completion.previous_hash(),
            duplicate_completion.canonical_hash(),
            duplicate_completion.payload().clone(),
        );
        assert!(
            Replica::from_events(session_id, vec![started, completed, duplicate_completion])
                .is_err()
        );
    }
}
