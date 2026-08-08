use crate::{Error, ErrorKind, EventHash, EventPayload, LogEvent};
use id_base::Id;
use time_base::Timestamp;

#[derive(Clone, Debug)]
pub struct EventLog {
    pub(crate) session_id: Id,
    pub(crate) events: Vec<LogEvent>,
}

impl EventLog {
    pub fn new(session_id: Id) -> Self {
        Self {
            session_id,
            events: Vec::new(),
        }
    }

    pub fn from_events(session_id: Id, events: Vec<LogEvent>) -> Result<Self, Error> {
        let log = Self { session_id, events };
        log.validate()?;
        Ok(log)
    }

    pub fn session_id(&self) -> Id {
        self.session_id
    }

    pub fn events(&self) -> &[LogEvent] {
        &self.events
    }

    pub fn last_hash(&self) -> Option<EventHash> {
        self.events.last().map(LogEvent::hash)
    }

    pub fn append(
        &mut self,
        event_id: Id,
        occurred_at: Timestamp,
        payload: EventPayload,
    ) -> Result<LogEvent, Error> {
        let sequence = u64::try_from(self.events.len())
            .ok()
            .and_then(|length| length.checked_add(1))
            .ok_or_else(|| event_log_err!(SequenceOverflow, "event sequence overflowed"))?;
        let event = LogEvent {
            session_id: self.session_id,
            sequence,
            event_id,
            occurred_at,
            previous_hash: self.last_hash(),
            hash: EventHash::ZERO,
            payload,
        };
        let event = LogEvent {
            hash: event.canonical_hash(),
            ..event
        };
        let mut events = self.events.clone();
        events.push(event.clone());
        Self::from_events(self.session_id, events)?;
        self.events.push(event.clone());
        Ok(event)
    }

    /// Appends an event received from another replica after validating the
    /// complete chain. Returns `false` when the exact event is already present.
    pub fn append_verified(&mut self, event: LogEvent) -> Result<bool, Error> {
        event.verify()?;
        if event.session_id() != self.session_id {
            return Err(event_log_err!(
                SequenceBreak,
                "event belongs to another session",
            ));
        }
        if event.sequence() == 0 {
            return Err(event_log_err!(
                SequenceBreak,
                "event sequence must be positive"
            ));
        }
        if let Ok(sequence) = usize::try_from(event.sequence())
            && sequence <= self.events.len()
        {
            let existing = self
                .events
                .get(sequence - 1)
                .ok_or_else(|| event_log_err!(SequenceBreak, "event sequence is invalid"))?;
            if existing == &event {
                return Ok(false);
            }
            return Err(event_log_err!(
                SequenceBreak,
                format!("event {} conflicts with the local log", event.sequence()),
            ));
        }

        let mut events = self.events.clone();
        events.push(event);
        let validated = Self::from_events(self.session_id, events)?;
        self.events = validated.events;
        Ok(true)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.events.is_empty() {
            return Err(event_log_err!(
                InvalidLifecycle,
                "a session log must begin with session-started",
            ));
        }
        let mut previous_hash = None;
        let mut completed = false;
        for (index, event) in self.events.iter().enumerate() {
            let expected_sequence = index as u64 + 1;
            if event.session_id() != self.session_id || event.sequence() != expected_sequence {
                return Err(event_log_err!(
                    SequenceBreak,
                    format!("event sequence breaks at {expected_sequence}"),
                ));
            }
            if event.previous_hash() != previous_hash {
                return Err(event_log_err!(
                    HashBreak,
                    format!(
                        "event {} points at the wrong previous hash",
                        event.sequence()
                    ),
                ));
            }
            event.verify()?;
            match event.payload() {
                EventPayload::SessionStarted if expected_sequence != 1 => {
                    return Err(event_log_err!(
                        InvalidLifecycle,
                        "session-started must be the first event",
                    ));
                }
                EventPayload::SessionStarted if index == 0 => {}
                EventPayload::SessionStarted => {
                    return Err(event_log_err!(
                        InvalidLifecycle,
                        "a session can only be started once",
                    ));
                }
                EventPayload::SessionCompleted if completed => {
                    return Err(event_log_err!(
                        InvalidLifecycle,
                        "a session can only be completed once",
                    ));
                }
                _ if index == 0 => {
                    return Err(event_log_err!(
                        InvalidLifecycle,
                        "a session log must begin with session-started",
                    ));
                }
                _ if completed => {
                    return Err(event_log_err!(
                        InvalidLifecycle,
                        "event follows session completion",
                    ));
                }
                EventPayload::SessionCompleted => completed = true,
                _ => {}
            }
            previous_hash = Some(event.hash());
        }
        Ok(())
    }
}
