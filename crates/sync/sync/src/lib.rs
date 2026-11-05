//! Runtime-neutral synchronization state for validated replica events.
//!
//! [`SyncState`] is the admission gate for remote wire events. It validates
//! event hashes before cursor advancement and commits one event at a time. A
//! cancellation or storage failure in a higher layer may therefore leave a
//! durable prefix; callers reload before retrying an uncertain operation.
//!
//! ```
//! use id_base::SessionId;
//! use tau_sync::SyncState;
//!
//! let state = SyncState::new(SessionId::new().unwrap());
//! assert_eq!(state.cursor().next_sequence, 1);
//! ```
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};

use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::{EventId, RequestId, SessionId};
use protocol::{Cursor, WireEvent};

error_base::define_error!(
    Error,
    ErrorKind,
    sync_err {
        WrongSession,
        OutOfOrder,
        PreviousHashMismatch,
        ConflictingDuplicate,
        HashHistoryMismatch,
        InvalidEvent,
        SequenceOverflow
    }
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IngestDecision {
    Applied,
    Duplicate,
}

/// A validated synchronization cursor and event-hash index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyncState {
    session_id: SessionId,
    cursor: Cursor,
    hashes: BTreeMap<u64, EventHash>,
    assistant_response_requests: HashSet<RequestId>,
    execution_requests: HashSet<RequestId>,
    approval_requests: HashSet<RequestId>,
}

/// Hash-only synchronization metadata that has not been validated against
/// canonical events.
///
/// This type can validate into [`SyncState`] only when callers provide the
/// complete event history. It deliberately does not expose event admission or
/// resume operations while its metadata remains unvalidated.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnvalidatedSyncState {
    session_id: SessionId,
    cursor: Cursor,
    hashes: BTreeMap<u64, EventHash>,
}

impl SyncState {
    /// Creates a cursor at the beginning of a session.
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            cursor: Cursor::beginning(),
            hashes: BTreeMap::new(),
            assistant_response_requests: HashSet::new(),
            execution_requests: HashSet::new(),
            approval_requests: HashSet::new(),
        }
    }

    /// Restores a cursor from hash-only metadata for legacy callers.
    ///
    /// This compatibility form validates sequence continuity but cannot
    /// reconstruct event canonical hashes from metadata alone. It is retained
    /// only for callers that cannot migrate immediately and must not be used
    /// as the canonical restoration path. New code should call
    /// [`Self::from_unvalidated_hash_history`] and then
    /// [`UnvalidatedSyncState::into_validated`].
    ///
    /// # Deprecated
    ///
    /// Use [`Self::from_unvalidated_hash_history`] followed by
    /// [`UnvalidatedSyncState::into_validated`] so the type system keeps
    /// unvalidated metadata separate from canonical synchronization state.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::OutOfOrder`] when sequence metadata is not
    /// contiguous or [`ErrorKind::SequenceOverflow`] when the cursor cannot
    /// advance. No partially restored state is returned.
    ///
    /// # Panics
    ///
    /// Never panics. Malformed sequence metadata is returned as a semantic
    /// error.
    #[deprecated(
        note = "hash-only restoration is unvalidated; use from_unvalidated_hash_history followed by into_validated"
    )]
    pub fn from_hash_history(
        session_id: SessionId,
        history: impl IntoIterator<Item = (u64, EventHash)>,
    ) -> Result<Self, Error> {
        Ok(Self::from_unvalidated_hash_history(session_id, history)?.into_legacy_sync_state())
    }

    /// Parses hash-only metadata without presenting it as canonical state.
    ///
    /// The metadata records sequence continuity and the supplied hashes, but
    /// cannot establish that those hashes belong to the corresponding event
    /// contents. Call [`UnvalidatedSyncState::into_validated`] with the
    /// complete event history before using the result as a synchronization
    /// cursor.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::OutOfOrder`] when sequence metadata is not
    /// contiguous or [`ErrorKind::SequenceOverflow`] when the cursor cannot
    /// advance. No partially parsed state is returned.
    ///
    /// # Panics
    ///
    /// Never panics. Malformed sequence metadata is returned as a semantic
    /// error.
    pub fn from_unvalidated_hash_history(
        session_id: SessionId,
        history: impl IntoIterator<Item = (u64, EventHash)>,
    ) -> Result<UnvalidatedSyncState, Error> {
        let mut state = UnvalidatedSyncState {
            session_id,
            cursor: Cursor::beginning(),
            hashes: BTreeMap::new(),
        };
        for (sequence, hash) in history {
            if sequence != state.cursor.next_sequence {
                return Err(sync_err!(OutOfOrder, "replica history is not contiguous",));
            }
            state.hashes.insert(sequence, hash);
            state.cursor = Cursor {
                next_sequence: sequence.checked_add(1).ok_or_else(|| {
                    sync_err!(SequenceOverflow, "sync cursor sequence overflowed")
                })?,
                last_hash: Some(hash.into()),
            };
        }
        Ok(state)
    }

    /// Restores a cursor from a complete, canonical event history. This
    /// verifies event hashes, session identity, sequence continuity, and
    /// lifecycle invariants before exposing the cursor.
    ///
    /// # Errors
    ///
    /// Returns a semantic event/sequence error and leaves no partially
    /// restored state visible to the caller.
    ///
    /// # Panics
    ///
    /// Never panics. Invalid event history is returned as a semantic error.
    pub fn from_history(
        session_id: SessionId,
        history: impl IntoIterator<Item = LogEvent>,
    ) -> Result<Self, Error> {
        let events: Vec<LogEvent> = history.into_iter().collect();
        EventLog::from_events(session_id, events.clone())
            .map_err(|error| sync_err!(InvalidEvent, "sync history failed validation", error,))?;

        let mut state = Self::new(session_id);
        for event in events {
            if let EventPayload::AssistantResponse(response) = event.payload() {
                state
                    .assistant_response_requests
                    .insert(response.request_id());
            }
            if let EventPayload::ExecutionResult(result) = event.payload() {
                state.execution_requests.insert(result.request_id());
            }
            if let EventPayload::ToolApprovalDecision(decision) = event.payload() {
                state.approval_requests.insert(decision.approval_id());
            }
            state.hashes.insert(event.sequence(), event.hash());
            state.cursor = Cursor {
                next_sequence: event.sequence().checked_add(1).ok_or_else(|| {
                    sync_err!(SequenceOverflow, "sync cursor sequence overflowed")
                })?,
                last_hash: Some(event.hash().into()),
            };
        }
        Ok(state)
    }

    /// Restores a cursor from a complete canonical event history.
    ///
    /// This compatibility spelling has the same validation and state
    /// guarantees as [`Self::from_history`]. The history must be supplied in
    /// ascending sequence order and must begin with a valid session-started
    /// event. Every event's session identity, sequence, lifecycle, previous
    /// hash, and canonical hash are checked before the returned cursor and
    /// hash index become visible.
    ///
    /// The input iterator is consumed and its events are copied into
    /// temporary in-memory validation state. The method performs no I/O,
    /// persistence, synchronization, task spawning, or mutation of caller
    /// state outside consuming the iterator. No partially restored
    /// `SyncState` is exposed when validation fails.
    ///
    /// # Ordering
    ///
    /// Events must be presented in their one-based ascending sequence order.
    /// The returned cursor points immediately after the final event, and its
    /// hash index preserves each event's sequence-to-hash association.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidEvent`] when the event history fails
    /// canonical event-log validation, including an invalid session,
    /// lifecycle, sequence, or hash chain. Returns
    /// [`ErrorKind::SequenceOverflow`] when the cursor cannot advance beyond
    /// the final event. The consumed history may not be reused, and no
    /// partially restored state is returned on error.
    ///
    /// # Panics
    ///
    /// Never panics for malformed event history or any validation failure.
    /// A panic originating from caller-provided iterator code is not caught by
    /// this method and is outside its validation contract.
    ///
    /// # Blocking
    ///
    /// This is a synchronous, in-memory operation. It performs no filesystem,
    /// network, database, lock, or executor blocking. The caller-provided
    /// iterator controls iteration cost and must not perform blocking work if
    /// the caller requires a non-blocking call.
    ///
    /// # Deadline and cancellation
    ///
    /// This method has no implicit deadline and cannot observe asynchronous
    /// cancellation once iteration has begun. A caller-owned deadline or
    /// cancellation policy must stop before calling this method or arrange
    /// execution outside the current task; no partial state is published.
    ///
    /// # Cleanup
    ///
    /// The method creates no task, connection, transaction, guard, or other
    /// externally owned resource, so it has no detached cleanup obligation.
    pub fn from_event_history(
        session_id: SessionId,
        history: impl IntoIterator<Item = LogEvent>,
    ) -> Result<Self, Error> {
        Self::from_history(session_id, history)
    }

    /// Returns the session identifier.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the passive protocol cursor representation.
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// Validates and admits one wire event.
    ///
    /// # Errors
    ///
    /// Returns a semantic error for a wrong session, invalid hash, duplicate
    /// conflict, sequence gap, previous-hash mismatch, or sequence overflow.
    /// The state is unchanged on error. An exact previously admitted event is
    /// reported as [`IngestDecision::Duplicate`] without changing the state;
    /// a valid next event is reported as [`IngestDecision::Applied`] after its
    /// hash and cursor entry are committed together.
    ///
    /// # Validation and invariants
    ///
    /// The wire event must belong to this session, be understood by the
    /// replica conversion boundary, use the next expected sequence, and point
    /// to the cursor's previous hash. A prior sequence is accepted only when
    /// its hash exactly matches the recorded hash. The next sequence must fit
    /// in `u64`; no cursor wraparound is permitted.
    ///
    /// # Side Effects
    ///
    /// The borrowed wire event is not modified. For `Duplicate` and every
    /// error, this `SyncState` remains unchanged. For `Applied`, exactly one
    /// sequence-to-hash entry and the cursor are updated after all validation
    /// succeeds; no persistence or protocol response is performed here.
    ///
    /// # Ordering
    ///
    /// Admission is strictly ordered by `cursor.next_sequence`. A gap is
    /// rejected, a matching earlier event is idempotent, and a conflicting
    /// earlier event is rejected. The cursor advances only by one event.
    ///
    /// # Panics
    ///
    /// Never panics for malformed wire input, wrong-session events, hash
    /// mismatches, duplicate conflicts, sequence gaps, or sequence overflow.
    ///
    /// # Blocking
    ///
    /// This is a synchronous, in-memory validation operation. It performs no
    /// filesystem, network, database, lock, or executor blocking and spawns no
    /// task. The caller-provided wire value controls validation cost.
    ///
    /// # Deadline and cancellation
    ///
    /// This method has no implicit deadline and no asynchronous cancellation
    /// point. A caller-owned deadline or cancellation policy must stop before
    /// calling it or arrange execution outside the current task; an error or
    /// cancellation between calls cannot leave a partial cursor update.
    ///
    /// # Cleanup
    ///
    /// No external resource, guard, transaction, or detached task is acquired,
    /// so there is no cleanup obligation after success, error, or caller
    /// cancellation.
    pub fn ingest(&mut self, event: &WireEvent) -> Result<IngestDecision, Error> {
        let session_id = SessionId::from(event.session_id);
        if session_id != self.session_id {
            return Err(sync_err!(WrongSession, "event belongs to another session",));
        }

        // Sync is the semantic admission gate for remote events. The event
        // log can preserve opaque records already present in local storage,
        // but a client must not advance its durable cursor for an event it
        // cannot interpret.
        let canonical = from_wire_event(event)?;
        let hash = EventHash::from(event.hash);
        let previous_hash = event.previous_hash.map(EventHash::from);
        if event.sequence < self.cursor.next_sequence {
            return match self.hashes.get(&event.sequence) {
                Some(existing) if existing == &hash => Ok(IngestDecision::Duplicate),
                _ => Err(sync_err!(
                    ConflictingDuplicate,
                    "received a conflicting event for an already applied sequence",
                )),
            };
        }
        if event.sequence > self.cursor.next_sequence {
            return Err(sync_err!(
                OutOfOrder,
                "received an event with a sequence gap",
            ));
        }
        if previous_hash.map(Into::into) != self.cursor.last_hash {
            return Err(sync_err!(
                PreviousHashMismatch,
                "event does not continue the local cursor",
            ));
        }
        if let EventPayload::AssistantResponse(response) = canonical.payload()
            && self
                .assistant_response_requests
                .contains(&response.request_id())
        {
            return Err(sync_err!(
                InvalidEvent,
                "assistant response request id is duplicated",
            ));
        }
        if let EventPayload::ExecutionResult(result) = canonical.payload()
            && self.execution_requests.contains(&result.request_id())
        {
            return Err(sync_err!(
                InvalidEvent,
                "execution request id is duplicated"
            ));
        }

        if let EventPayload::ToolApprovalDecision(decision) = canonical.payload()
            && self.approval_requests.contains(&decision.approval_id())
        {
            return Err(sync_err!(
                InvalidEvent,
                "tool approval request is duplicated"
            ));
        }
        let next_sequence = event
            .sequence
            .checked_add(1)
            .ok_or_else(|| sync_err!(SequenceOverflow, "sync cursor sequence overflowed"))?;
        self.hashes.insert(event.sequence, hash);
        if let EventPayload::AssistantResponse(response) = canonical.payload() {
            self.assistant_response_requests
                .insert(response.request_id());
        }
        if let EventPayload::ExecutionResult(result) = canonical.payload() {
            self.execution_requests.insert(result.request_id());
        }
        if let EventPayload::ToolApprovalDecision(decision) = canonical.payload() {
            self.approval_requests.insert(decision.approval_id());
        }
        self.cursor = Cursor {
            next_sequence,
            last_hash: Some(hash.into()),
        };
        Ok(IngestDecision::Applied)
    }

    /// Builds a passive protocol resume request.
    pub fn resume(&self, request_id: RequestId) -> protocol::ResumeRequest {
        protocol::ResumeRequest {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            cursor: self.cursor,
        }
    }
}

impl UnvalidatedSyncState {
    /// Returns the session identifier carried by the metadata.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the metadata cursor without validating event contents.
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// Validates the metadata against a complete canonical event history.
    ///
    /// The returned [`SyncState`] is built from the validated event history,
    /// not from the metadata alone. The metadata must match the resulting
    /// event hashes and cursor exactly.
    ///
    /// # Errors
    ///
    /// Returns the canonical history validation error when the supplied
    /// events have an invalid session, sequence, lifecycle, or hash chain.
    /// Returns [`ErrorKind::HashHistoryMismatch`] when valid events do not
    /// match the hash-only metadata. No validated state is returned on error.
    ///
    /// # Panics
    ///
    /// Never panics. Invalid metadata or event history is returned as a
    /// semantic error.
    pub fn into_validated(
        self,
        history: impl IntoIterator<Item = LogEvent>,
    ) -> Result<SyncState, Error> {
        let state = SyncState::from_history(self.session_id, history)?;
        if state.cursor != self.cursor || state.hashes != self.hashes {
            return Err(sync_err!(
                HashHistoryMismatch,
                "hash-only metadata does not match canonical event history",
            ));
        }
        Ok(state)
    }

    fn into_legacy_sync_state(self) -> SyncState {
        SyncState {
            session_id: self.session_id,
            cursor: self.cursor,
            hashes: self.hashes,
            assistant_response_requests: HashSet::new(),
            execution_requests: HashSet::new(),
            approval_requests: HashSet::new(),
        }
    }
}

fn from_wire_event(event: &WireEvent) -> Result<LogEvent, Error> {
    let payload = match &event.payload {
        protocol::WireEventPayload::SessionStarted => EventPayload::SessionStarted,
        protocol::WireEventPayload::Message { content } => EventPayload::Message {
            content: content.clone(),
        },
        protocol::WireEventPayload::AssistantResponse {
            request_id,
            content,
        } => EventPayload::AssistantResponse(
            event_log::AssistantResponse::try_new((*request_id).into(), content.clone()).map_err(
                |error| sync_err!(InvalidEvent, "assistant response event is invalid", error,),
            )?,
        ),
        protocol::WireEventPayload::ExecutionResult {
            request_id,
            command_identity,
            outcome,
            stdout_artifact,
            stderr_artifact,
            stdout_truncated,
            stderr_truncated,
        } => EventPayload::ExecutionResult(
            event_log::ExecutionResult::try_new(
                (*request_id).into(),
                (*command_identity).into(),
                wire_outcome(*outcome),
                *stdout_artifact,
                *stderr_artifact,
                *stdout_truncated,
                *stderr_truncated,
            )
            .map_err(|error| {
                sync_err!(InvalidEvent, "execution result event is invalid", error,)
            })?,
        ),
        protocol::WireEventPayload::Checkpoint { label } => EventPayload::Checkpoint {
            label: label.clone(),
        },
        protocol::WireEventPayload::ToolApprovalDecision {
            approval_id,
            tool_call_id,
            tool_name,
            outcome,
        } => EventPayload::ToolApprovalDecision(
            event_log::ToolApprovalDecision::try_new(
                (*approval_id).into(),
                tool_call_id.clone(),
                tool_name.clone(),
                match outcome {
                    protocol::ToolApprovalOutcome::Approved => {
                        event_log::ToolApprovalOutcome::Approved
                    }
                    protocol::ToolApprovalOutcome::Denied => event_log::ToolApprovalOutcome::Denied,
                    protocol::ToolApprovalOutcome::TimedOut => {
                        event_log::ToolApprovalOutcome::TimedOut
                    }
                    protocol::ToolApprovalOutcome::Cancelled => {
                        event_log::ToolApprovalOutcome::Cancelled
                    }
                    protocol::ToolApprovalOutcome::Disconnected => {
                        event_log::ToolApprovalOutcome::Disconnected
                    }
                },
            )
            .map_err(|error| sync_err!(InvalidEvent, "tool approval event is invalid", error))?,
        ),
        protocol::WireEventPayload::ModelProfileSelected { profile } => {
            EventPayload::ModelProfileSelected {
                profile: profile.clone(),
            }
        }
        protocol::WireEventPayload::SessionCompleted => EventPayload::SessionCompleted,
        protocol::WireEventPayload::Unknown { event_type, .. } => {
            return Err(sync_err!(
                InvalidEvent,
                format!("unsupported wire event payload: {event_type}"),
            ));
        }
    };
    let occurred_at = event
        .occurred_at
        .to_timestamp()
        .map_err(|error| sync_err!(InvalidEvent, "wire event timestamp is invalid", error,))?;
    let previous_hash = event
        .previous_hash
        .map(|bytes| EventHash::from_bytes(&bytes))
        .transpose()
        .map_err(|error| sync_err!(InvalidEvent, "wire event previous hash is invalid", error,))?;
    let hash = EventHash::from_bytes(&event.hash)
        .map_err(|error| sync_err!(InvalidEvent, "wire event hash is invalid", error,))?;
    let log_event = LogEvent::from_storage(
        SessionId::from(event.session_id),
        event.sequence,
        EventId::from(event.event_id),
        occurred_at,
        previous_hash,
        hash,
        payload,
    )
    .map_err(|error| sync_err!(InvalidEvent, "wire event hash is invalid", error,))?;
    Ok(log_event)
}

pub mod prelude;
pub mod re_exports;

fn wire_outcome(outcome: protocol::ExecutionOutcome) -> event_log::ExecutionOutcome {
    match outcome {
        protocol::ExecutionOutcome::Exited { code } => event_log::ExecutionOutcome::Exited { code },
        protocol::ExecutionOutcome::TimedOut => event_log::ExecutionOutcome::TimedOut,
        protocol::ExecutionOutcome::Cancelled => event_log::ExecutionOutcome::Cancelled,
    }
}

#[cfg(test)]
fn domain_outcome(outcome: event_log::ExecutionOutcome) -> protocol::ExecutionOutcome {
    match outcome {
        event_log::ExecutionOutcome::Exited { code } => protocol::ExecutionOutcome::Exited { code },
        event_log::ExecutionOutcome::TimedOut => protocol::ExecutionOutcome::TimedOut,
        event_log::ExecutionOutcome::Cancelled => protocol::ExecutionOutcome::Cancelled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use event_log::EventPayload;
    use protocol::{WireEventPayload, WireTimestamp};

    fn history() -> (SessionId, Vec<LogEvent>) {
        let session_id = SessionId::new().unwrap();
        let mut log = EventLog::new(session_id);
        log.append(
            EventId::new().unwrap(),
            time_base::Timestamp::from_unix_timestamp(1).unwrap(),
            EventPayload::SessionStarted,
        )
        .unwrap();
        log.append(
            EventId::new().unwrap(),
            time_base::Timestamp::from_unix_timestamp(2).unwrap(),
            EventPayload::Message {
                content: "hello".into(),
            },
        )
        .unwrap();
        (session_id, log.events().to_vec())
    }

    fn wire(event: &LogEvent) -> WireEvent {
        WireEvent {
            session_id: event.session_id().into(),
            sequence: event.sequence(),
            event_id: event.event_id().into(),
            occurred_at: WireTimestamp::from_timestamp(event.occurred_at()),
            previous_hash: event.previous_hash().map(|hash| *hash.as_bytes()),
            hash: *event.hash().as_bytes(),
            payload: match event.payload() {
                EventPayload::SessionStarted => WireEventPayload::SessionStarted,
                EventPayload::Message { content } => WireEventPayload::Message {
                    content: content.clone(),
                },
                EventPayload::AssistantResponse(response) => WireEventPayload::AssistantResponse {
                    request_id: response.request_id().into(),
                    content: response.content().to_owned(),
                },
                EventPayload::ExecutionResult(result) => WireEventPayload::ExecutionResult {
                    request_id: result.request_id().into_uuid(),
                    command_identity: result.command_identity().into_bytes(),
                    outcome: domain_outcome(result.outcome()),
                    stdout_artifact: result.stdout_artifact(),
                    stderr_artifact: result.stderr_artifact(),
                    stdout_truncated: result.stdout_truncated(),
                    stderr_truncated: result.stderr_truncated(),
                },
                EventPayload::Checkpoint { label } => WireEventPayload::Checkpoint {
                    label: label.clone(),
                },
                EventPayload::ToolApprovalDecision(decision) => {
                    WireEventPayload::ToolApprovalDecision {
                        approval_id: decision.approval_id().into(),
                        tool_call_id: decision.tool_call_id().to_owned(),
                        tool_name: decision.tool_name().to_owned(),
                        outcome: match decision.outcome() {
                            event_log::ToolApprovalOutcome::Approved => {
                                protocol::ToolApprovalOutcome::Approved
                            }
                            event_log::ToolApprovalOutcome::Denied => {
                                protocol::ToolApprovalOutcome::Denied
                            }
                            event_log::ToolApprovalOutcome::TimedOut => {
                                protocol::ToolApprovalOutcome::TimedOut
                            }
                            event_log::ToolApprovalOutcome::Cancelled => {
                                protocol::ToolApprovalOutcome::Cancelled
                            }
                            event_log::ToolApprovalOutcome::Disconnected => {
                                protocol::ToolApprovalOutcome::Disconnected
                            }
                        },
                    }
                }
                EventPayload::ModelProfileSelected { profile } => {
                    WireEventPayload::ModelProfileSelected {
                        profile: profile.clone(),
                    }
                }
                EventPayload::SessionCompleted => WireEventPayload::SessionCompleted,
                EventPayload::Unknown { event_type, data } => WireEventPayload::Unknown {
                    event_type: event_type.clone(),
                    data: data.clone(),
                },
            },
        }
    }

    fn first_two(events: &[LogEvent]) -> (&LogEvent, &LogEvent) {
        (
            events.first().expect("history has a first event"),
            events.get(1).expect("history has a second event"),
        )
    }

    #[test]
    fn approval_replay_and_duplicate_decisions_preserve_cursor() {
        let session_id = SessionId::new().unwrap();
        let mut log = EventLog::new(session_id);
        let started = log
            .append(
                EventId::new().unwrap(),
                time_base::Timestamp::UNIX_EPOCH,
                EventPayload::SessionStarted,
            )
            .unwrap()
            .clone();
        let decision = event_log::ToolApprovalDecision::try_new(
            RequestId::new().unwrap(),
            "call-1".into(),
            "run_command".into(),
            event_log::ToolApprovalOutcome::Denied,
        )
        .unwrap();
        let event = log
            .append(
                EventId::new().unwrap(),
                time_base::Timestamp::UNIX_EPOCH,
                EventPayload::ToolApprovalDecision(decision.clone()),
            )
            .unwrap()
            .clone();
        let mut state = SyncState::new(session_id);
        state.ingest(&wire(&started)).unwrap();
        assert_eq!(
            state.ingest(&wire(&event)).unwrap(),
            IngestDecision::Applied
        );
        assert_eq!(
            state.ingest(&wire(&event)).unwrap(),
            IngestDecision::Duplicate
        );
        let duplicate = LogEvent::new(
            session_id,
            3,
            EventId::new().unwrap(),
            time_base::Timestamp::UNIX_EPOCH,
            Some(event.hash()),
            EventPayload::ToolApprovalDecision(decision),
        )
        .unwrap();
        let cursor = state.cursor();
        assert!(state.ingest(&wire(&duplicate)).is_err());
        assert_eq!(state.cursor(), cursor);
        assert_eq!(
            SyncState::from_history(session_id, log.events().to_vec()).unwrap(),
            state
        );
    }

    #[test]
    fn resumes_in_order_and_replays_idempotently() {
        let (session_id, events) = history();
        let (first_event, second_event) = first_two(&events);
        let first = wire(first_event);
        let second = wire(second_event);
        let mut state = SyncState::new(session_id);
        assert_eq!(state.ingest(&first).unwrap(), IngestDecision::Applied);
        assert_eq!(state.ingest(&first).unwrap(), IngestDecision::Duplicate);
        assert_eq!(state.ingest(&second).unwrap(), IngestDecision::Applied);
        assert_eq!(state.cursor().next_sequence, 3);
    }

    #[test]
    fn rejects_duplicate_assistant_response_request_before_cursor_advance() {
        let session_id = SessionId::new().unwrap();
        let request_id = RequestId::new().unwrap();
        let mut log = EventLog::new(session_id);
        let started = log
            .append(
                EventId::new().unwrap(),
                time_base::Timestamp::from_unix_timestamp(1).unwrap(),
                EventPayload::SessionStarted,
            )
            .unwrap();
        let first = log
            .append(
                EventId::new().unwrap(),
                time_base::Timestamp::from_unix_timestamp(2).unwrap(),
                EventPayload::AssistantResponse(
                    event_log::AssistantResponse::try_new(request_id, "first").unwrap(),
                ),
            )
            .unwrap();
        let duplicate = LogEvent::new(
            session_id,
            3,
            EventId::new().unwrap(),
            time_base::Timestamp::from_unix_timestamp(3).unwrap(),
            Some(first.hash()),
            EventPayload::AssistantResponse(
                event_log::AssistantResponse::try_new(request_id, "second").unwrap(),
            ),
        )
        .unwrap();
        let mut state = SyncState::from_history(session_id, vec![started, first]).unwrap();
        let before = state.clone();
        let error = state.ingest(&wire(&duplicate)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidEvent);
        assert_eq!(state, before);
    }

    #[test]
    fn rejects_sequence_gaps() {
        let (session_id, events) = history();
        let (_, second_event) = first_two(&events);
        let mut state = SyncState::new(session_id);
        let error = state.ingest(&wire(second_event)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::OutOfOrder);
    }

    #[test]
    fn validates_history_hashes_before_building_cursor() {
        let (_session_id, events) = history();
        let (_, second_event) = first_two(&events);
        let error = LogEvent::from_storage(
            second_event.session_id(),
            second_event.sequence(),
            second_event.event_id(),
            second_event.occurred_at(),
            second_event.previous_hash(),
            second_event.hash(),
            EventPayload::Message {
                content: "tampered".into(),
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), event_log::ErrorKind::HashBreak);
    }

    #[test]
    fn rejects_hash_mismatch_before_duplicate_classification() {
        let (session_id, events) = history();
        let (first_event, _) = first_two(&events);
        let first = wire(first_event);
        let mut altered = wire(first_event);
        altered.payload = WireEventPayload::Message {
            content: "not the start event".into(),
        };
        let mut state = SyncState::new(session_id);
        state.ingest(&first).unwrap();
        let error = state.ingest(&altered).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidEvent);
    }

    #[test]
    fn rejects_unknown_wire_events_without_advancing_cursor() {
        let (session_id, events) = history();
        let (first_event, second_event) = first_two(&events);
        let mut state = SyncState::new(session_id);
        state.ingest(&wire(first_event)).unwrap();

        let mut unknown = wire(second_event);
        unknown.payload = WireEventPayload::Unknown {
            event_type: "FutureEvent".into(),
            data: r#"{"value":1}"#.into(),
        };

        let error = state.ingest(&unknown).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidEvent);
        assert_eq!(state.cursor().next_sequence, 2);
        assert_eq!(
            state.cursor().last_hash,
            Some(*first_event.hash().as_bytes())
        );
    }

    #[test]
    fn rejects_cursor_sequence_overflow() {
        let (session_id, events) = history();
        let (first_event, _) = first_two(&events);
        let previous_hash = EventHash::from([7; 32]);
        let event = LogEvent::new(
            session_id,
            u64::MAX,
            EventId::new().unwrap(),
            first_event.occurred_at(),
            Some(previous_hash),
            EventPayload::Message {
                content: "last".into(),
            },
        )
        .unwrap();
        let mut state = SyncState {
            session_id,
            cursor: Cursor {
                next_sequence: u64::MAX,
                last_hash: Some(previous_hash.into()),
            },
            hashes: BTreeMap::new(),
            assistant_response_requests: HashSet::new(),
            execution_requests: HashSet::new(),
            approval_requests: HashSet::new(),
        };
        let error = state.ingest(&wire(&event)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::SequenceOverflow);
    }

    #[test]
    fn converts_hash_metadata_only_after_canonical_validation() {
        let (session_id, events) = history();
        let metadata = SyncState::from_unvalidated_hash_history(
            session_id,
            events.iter().map(|event| (event.sequence(), event.hash())),
        )
        .unwrap();

        let state = metadata.into_validated(events).unwrap();

        assert_eq!(state.cursor().next_sequence, 3);
    }

    #[test]
    #[expect(deprecated, reason = "exercise the compatibility constructor")]
    fn retains_deprecated_hash_history_compatibility() {
        let (session_id, events) = history();
        let state = SyncState::from_hash_history(
            session_id,
            events.iter().map(|event| (event.sequence(), event.hash())),
        )
        .unwrap();

        assert_eq!(state.cursor().next_sequence, 3);
    }

    #[test]
    fn rejects_hash_metadata_that_does_not_match_canonical_history() {
        let (session_id, events) = history();
        let (_, second_event) = first_two(&events);
        let metadata = SyncState::from_unvalidated_hash_history(
            session_id,
            [(1, EventHash::from([0xa5; 32])), (2, second_event.hash())],
        )
        .unwrap();

        let error = metadata.into_validated(events).unwrap_err();

        assert_eq!(error.kind(), ErrorKind::HashHistoryMismatch);
    }

    #[test]
    fn rejects_non_contiguous_hash_metadata() {
        let session_id = SessionId::new().unwrap();
        let error = SyncState::from_unvalidated_hash_history(
            session_id,
            [(2, EventHash::from([0xa5; 32]))],
        )
        .unwrap_err();

        assert_eq!(error.kind(), ErrorKind::OutOfOrder);
    }
}
