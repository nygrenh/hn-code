use crate::prelude::*;
use id_base::{EventId, RequestId, SessionId};
use std::collections::HashSet;
use time_base::Timestamp;

/// A session-scoped, append-only event log.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventLog {
    pub(crate) session_id: SessionId,
    pub(crate) events: Vec<LogEvent>,
}

impl EventLog {
    /// Starts an empty log for a session. The log becomes valid after its
    /// first `SessionStarted` event is appended.
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            events: Vec::new(),
        }
    }

    /// Restores and validates a complete event history.
    ///
    /// # Errors
    ///
    /// Returns a semantic lifecycle, sequence, or hash error without
    /// modifying the supplied vector.
    /// The restored log is created only after complete validation; this is a
    /// pure in-memory operation with no I/O or blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for an empty, malformed, or otherwise
    /// invalid event history.
    pub fn from_events(session_id: SessionId, events: Vec<LogEvent>) -> Result<Self, Error> {
        let log = Self { session_id, events };
        log.validate()?;
        Ok(log)
    }

    /// Returns the session that owns this log.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Borrows the validated event history in sequence order.
    pub fn events(&self) -> &[LogEvent] {
        &self.events
    }

    /// Returns the last event hash, if the log has an event.
    pub fn last_hash(&self) -> Option<EventHash> {
        self.events.last().map(LogEvent::hash)
    }

    /// Appends and hashes a locally-created event.
    ///
    /// # Errors
    ///
    /// Returns a lifecycle or sequence error and leaves the log unchanged.
    /// The candidate event and validation copy are in-memory only; no
    /// external state is changed on success or error.
    ///
    /// # Panics
    ///
    /// This method does not panic for an invalid lifecycle, sequence, or
    /// event payload.
    pub fn append(
        &mut self,
        event_id: EventId,
        occurred_at: Timestamp,
        payload: EventPayload,
    ) -> Result<LogEvent, Error> {
        let sequence = u64::try_from(self.events.len())
            .ok()
            .and_then(|length| length.checked_add(1))
            .ok_or_else(|| event_log_err!(SequenceOverflow, "event sequence overflowed"))?;
        let event = LogEvent::new(
            self.session_id,
            sequence,
            event_id,
            occurred_at,
            self.last_hash(),
            payload,
        )?;
        let mut events = self.events.clone();
        events.push(event.clone());
        Self::from_events(self.session_id, events)?;
        self.events.push(event.clone());
        Ok(event)
    }

    /// Appends an event received from another replica after validating the
    /// complete chain. Returns `false` when the exact event is already present.
    /// Appends a remote event only after intrinsic and chain validation.
    ///
    /// # Errors
    ///
    /// Returns a semantic validation error and leaves the log unchanged.
    /// The candidate history is validated before the live log is replaced;
    /// this operation performs no I/O or blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for a wrong-session, out-of-order,
    /// duplicate, or hash-inconsistent event.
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

    /// Rechecks all sequence, lifecycle, and hash-chain invariants.
    ///
    /// # Errors
    ///
    /// Returns the first semantic invariant failure encountered.
    /// Validation is read-only and performs no I/O or blocking.
    ///
    /// # Panics
    ///
    /// This method does not panic for an empty, malformed, out-of-order, or
    /// hash-inconsistent history.
    pub fn validate(&self) -> Result<(), Error> {
        if self.events.is_empty() {
            return Err(event_log_err!(
                InvalidLifecycle,
                "a session log must begin with session-started",
            ));
        }
        let mut previous_hash = None;
        let mut completed = false;
        let mut event_ids = HashSet::with_capacity(self.events.len());
        let mut assistant_request_ids = HashSet::<RequestId>::with_capacity(self.events.len());
        let mut execution_request_ids = HashSet::<RequestId>::with_capacity(self.events.len());
        let mut approval_request_ids = HashSet::<RequestId>::with_capacity(self.events.len());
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
            if !event_ids.insert(event.event_id()) {
                return Err(event_log_err!(
                    InvalidEvent,
                    "event identifier is duplicated in the session history",
                ));
            }
            if let EventPayload::AssistantResponse(response) = event.payload()
                && !assistant_request_ids.insert(response.request_id())
            {
                return Err(event_log_err!(
                    InvalidEvent,
                    "assistant response request id is duplicated in the session history",
                ));
            }
            if let EventPayload::ExecutionResult(result) = event.payload()
                && !execution_request_ids.insert(result.request_id())
            {
                return Err(event_log_err!(
                    InvalidEvent,
                    "execution request id is duplicated in the session history"
                ));
            }
            if let EventPayload::ToolApprovalDecision(decision) = event.payload()
                && !approval_request_ids.insert(decision.approval_id())
            {
                return Err(event_log_err!(
                    InvalidEvent,
                    "tool approval id is duplicated in the session history"
                ));
            }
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
