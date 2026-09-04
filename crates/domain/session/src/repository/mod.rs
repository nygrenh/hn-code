use crate::prelude::*;
use base::BoxFuture;
use domain::ProjectId;
use event_log::{EventHash, LogEvent};
use time_base::Timestamp;

/// The largest event page that a repository may materialize for history reads.
pub const MAX_SESSION_EVENT_PAGE_EVENTS: usize = 128;

/// The largest session-listing page that a repository may materialize.
///
/// This is a separate bound from [`MAX_SESSION_EVENT_PAGE_EVENTS`]: session
/// listings and event histories operate at different natural scales.
pub const MAX_SESSION_LIST_PAGE_SESSIONS: usize = 128;

/// A cheap-to-materialize summary of one session, for listing purposes.
///
/// Unlike [`SessionSnapshot`], this type never projects event content, so a
/// listing query can be answered from `session_metadata` alone without
/// touching `session_events`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionSummary {
    id: SessionId,
    project_id: ProjectId,
    created_at: Timestamp,
    status: SessionStatus,
}

impl SessionSummary {
    /// Creates a session summary from its already-validated components.
    pub const fn new(
        id: SessionId,
        project_id: ProjectId,
        created_at: Timestamp,
        status: SessionStatus,
    ) -> Self {
        Self {
            id,
            project_id,
            created_at,
            status,
        }
    }

    /// Returns the session identifier.
    pub const fn id(&self) -> SessionId {
        self.id
    }

    /// Returns the owning project identifier.
    pub const fn project_id(&self) -> ProjectId {
        self.project_id
    }

    /// Returns the session creation timestamp.
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// Returns the current lifecycle status.
    pub const fn status(&self) -> SessionStatus {
        self.status
    }
}

/// A bounded, ordered page of session summaries, cursor-paginated by
/// [`SessionId`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionListPage {
    sessions: Vec<SessionSummary>,
    has_more: bool,
}

impl SessionListPage {
    /// Creates a page after checking its resource-bound metadata.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidLifecycle`] when `sessions` exceeds
    /// [`MAX_SESSION_LIST_PAGE_SESSIONS`]. This is a pure in-memory check and
    /// performs no I/O; the supplied sessions are not modified.
    ///
    /// # Panics
    ///
    /// This method does not panic for an empty or oversized page.
    pub fn new(sessions: Vec<SessionSummary>, has_more: bool) -> Result<Self, Error> {
        if sessions.len() > MAX_SESSION_LIST_PAGE_SESSIONS {
            return Err(session_err!(
                InvalidLifecycle,
                "session list page exceeds its configured limit",
            ));
        }
        Ok(Self { sessions, has_more })
    }

    /// Borrows the session summaries in ascending creation-time order.
    pub fn sessions(&self) -> &[SessionSummary] {
        &self.sessions
    }

    /// Reports whether another bounded page follows this one.
    pub const fn has_more(&self) -> bool {
        self.has_more
    }
}

/// A bounded, ordered slice of a session event history.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionEventPage {
    events: Vec<LogEvent>,
    persisted_last_sequence: u64,
    cursor_hash: Option<EventHash>,
    has_more: bool,
}

impl SessionEventPage {
    /// Creates a page after checking its ordering and resource-bound metadata.
    ///
    /// `cursor_hash` is the hash of the event immediately before the first
    /// returned event, or `None` when the page starts at sequence one.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidLifecycle`] when the page is too large,
    /// unordered, inconsistent with its persisted end, or has a broken cursor
    /// relationship. The supplied events are not modified.
    /// This is a pure in-memory validation and performs no I/O or blocking;
    /// no page is returned or external state changed on error.
    ///
    /// # Panics
    ///
    /// This method does not panic for an empty, oversized, unordered, or
    /// otherwise inconsistent page.
    pub fn new(
        events: Vec<LogEvent>,
        persisted_last_sequence: u64,
        cursor_hash: Option<EventHash>,
        has_more: bool,
    ) -> Result<Self, Error> {
        if events.len() > MAX_SESSION_EVENT_PAGE_EVENTS {
            return Err(session_err!(
                InvalidLifecycle,
                "session event page exceeds its configured limit",
            ));
        }
        if let Some(first) = events.first() {
            if first.previous_hash() != cursor_hash {
                return Err(session_err!(
                    InvalidLifecycle,
                    "session event page cursor does not match its first event",
                ));
            }
            for pair in events.windows(2) {
                if let (Some(previous), Some(current)) = (pair.first(), pair.get(1))
                    && current.sequence() != previous.sequence().saturating_add(1)
                {
                    return Err(session_err!(
                        InvalidLifecycle,
                        "session event page is not ordered",
                    ));
                }
            }
            let last_sequence = first
                .sequence()
                .checked_add(events.len() as u64 - 1)
                .ok_or_else(|| {
                    session_err!(InvalidLifecycle, "session event sequence overflowed")
                })?;
            if last_sequence > persisted_last_sequence
                || (has_more && last_sequence == persisted_last_sequence)
                || (!has_more && last_sequence != persisted_last_sequence)
            {
                return Err(session_err!(
                    InvalidLifecycle,
                    "session event page end is inconsistent",
                ));
            }
        } else if has_more || cursor_hash.is_none() && persisted_last_sequence != 0 {
            return Err(session_err!(
                InvalidLifecycle,
                "empty session event page metadata is inconsistent",
            ));
        }
        Ok(Self {
            events,
            persisted_last_sequence,
            cursor_hash,
            has_more,
        })
    }

    /// Borrows the events in ascending sequence order.
    pub fn events(&self) -> &[LogEvent] {
        &self.events
    }

    /// Returns the last sequence persisted when this page was read.
    pub const fn persisted_last_sequence(&self) -> u64 {
        self.persisted_last_sequence
    }

    /// Returns the hash immediately before the page, when one exists.
    pub const fn cursor_hash(&self) -> Option<EventHash> {
        self.cursor_hash
    }

    /// Reports whether another bounded page follows this one.
    pub const fn has_more(&self) -> bool {
        self.has_more
    }
}

/// An open, object-compatible persistence port for validated sessions.
///
/// Downstream crates may implement this trait. Implementations must be
/// thread-safe, preserve the session/event invariants at their boundary, and
/// keep each returned future tied to the borrow of `self`. Append operations
/// may commit a durable prefix if the adapter documents that behavior; callers
/// should reload after an uncertain cancellation or operational error.
pub trait SessionRepository: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Persists a newly-created session.
    ///
    /// The session and its initial events are persisted as one logical create
    /// operation. Implementations must either make that operation atomic or
    /// document the partial state that may remain after an uncertain failure.
    /// Initial events retain the session's ascending sequence order.
    ///
    /// # Errors
    ///
    /// Returns the adapter's semantic persistence error without hiding its
    /// source chain. Errors may represent invalid session data, an existing
    /// session, or an operational persistence failure; an error does not by
    /// itself prove that no durable state was written.
    ///
    /// The caller owns the deadline and cancellation policy. Implementations
    /// must observe cancellation at their asynchronous I/O points. Cancellation
    /// before an atomic commit must leave the repository unchanged; cancellation
    /// during or after commit may make the durable result uncertain, so callers
    /// must reload before retrying. Implementations must not block an async
    /// executor thread, detach work, or leave transaction/connection cleanup to
    /// the caller after the future is dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for invalid session data, persistence
    /// failures, deadline expiry, or cancellation. Implementations must
    /// document any additional private caller precondition rather than using a
    /// panic for an externally reachable failure.
    fn create<'a>(&'a self, session: Session) -> BoxFuture<'a, Result<(), Self::Error>>;

    /// Looks up a durable idempotent session-creation result.
    ///
    /// A matching request and command identity returns the original session;
    /// reuse of the request identifier with another identity is an error.
    /// This read occurs before callers generate candidate identifiers, so a
    /// committed retry does not depend on entropy.
    ///
    /// # Errors
    ///
    /// Returns the adapter's typed conflict for identity reuse, invalid-data
    /// error for a corrupt mapping, or source-preserving operational error.
    ///
    /// The caller owns the deadline. Cancellation at an asynchronous I/O point
    /// leaves storage unchanged. The lookup is read-only, returns a fully
    /// validated session in event order, must not block an executor thread, and
    /// releases all resources without detached cleanup when dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for malformed persisted data, conflicts,
    /// operational failure, deadline expiry, or cancellation.
    fn load_created<'a>(
        &'a self,
        key: IdempotencyKey,
    ) -> BoxFuture<'a, Result<Option<CreateResult>, Self::Error>>;

    /// Atomically creates a session or replays a concurrent/prior create.
    ///
    /// The session, initial events, and idempotency record form one atomic
    /// commit. Implementations must recheck the key inside the serialized write
    /// boundary. A matching record returns the original session; an incompatible
    /// identity is an error. Cancellation before commit leaves no result, while
    /// cancellation racing with commit is recovered through [`Self::load_created`].
    ///
    /// # Errors
    ///
    /// Returns the adapter's typed conflict, invalid-data, or source-preserving
    /// operational error. An error racing with commit does not prove absence;
    /// callers retry the lookup with the same key.
    ///
    /// The caller owns the deadline. Initial events retain domain order. The
    /// implementation must not block an executor thread or detach work; dropping
    /// the future releases transaction resources, with only an already-completed
    /// atomic commit allowed to remain durable.
    ///
    /// # Panics
    ///
    /// This operation must not panic for invalid session data, key conflicts,
    /// persistence failure, deadline expiry, or cancellation.
    fn create_idempotent<'a>(
        &'a self,
        session: Session,
        key: IdempotencyKey,
    ) -> BoxFuture<'a, Result<CreateResult, Self::Error>>;

    /// Loads a session, returning `None` when it does not exist.
    ///
    /// This operation is read-only and returns a validated session projection.
    /// A successful projection preserves the session's event sequence order.
    ///
    /// # Errors
    ///
    /// Returns the adapter's source-preserving load or persistence error. A
    /// failed load does not imply that a session is absent, and does not grant
    /// permission to treat malformed persisted data as `None`.
    ///
    /// The caller owns the deadline and cancellation policy. Implementations
    /// must observe cancellation at their asynchronous I/O points. The method
    /// has no durable partial commit: cancellation or error leaves repository
    /// state unchanged. Implementations must not block an async executor thread
    /// and must release any transaction, connection, or guard when the future
    /// completes, errors, or is dropped; no cleanup task may be detached.
    ///
    /// # Panics
    ///
    /// This operation must not panic for a missing session, malformed persisted
    /// data, persistence failure, deadline expiry, or cancellation.
    fn load<'a>(
        &'a self,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<Option<Session>, Self::Error>>;

    /// Loads an ordered, bounded event page beginning at `next_sequence`.
    ///
    /// `page_events` must be positive and no larger than
    /// [`MAX_SESSION_EVENT_PAGE_EVENTS`]. A cursor at the persisted end is
    /// valid and returns an empty page. Implementations must not materialize
    /// the complete event history for this operation.
    ///
    /// # Errors
    ///
    /// Returns a semantic error for an invalid page request or an ahead
    /// cursor, and the adapter's source-preserving persistence error for
    /// operational failures or invalid persisted rows.
    ///
    /// The caller owns the deadline. Cancellation may be observed at any
    /// adapter await point; because this operation is read-only, it has no
    /// partial commit and leaves the repository unchanged. A successful page
    /// is ordered by ascending event sequence and contains at most
    /// `page_events` events. Implementations must not block an async executor
    /// thread, must not detach work, and must release any transaction or
    /// guard before the returned future is dropped or completes.
    ///
    /// # Panics
    ///
    /// This operation must not panic for an invalid page request, malformed
    /// persisted row, persistence failure, deadline expiry, or cancellation.
    fn load_page<'a>(
        &'a self,
        session_id: SessionId,
        next_sequence: u64,
        page_events: usize,
    ) -> BoxFuture<'a, Result<Option<SessionEventPage>, Self::Error>>;

    /// Lists sessions ordered by ascending creation time, bounded and
    /// cursor-paginated.
    ///
    /// `after` is the identifier of the last session already seen by the
    /// caller, or `None` to start from the oldest session. `page_sessions`
    /// must be positive and no larger than [`MAX_SESSION_LIST_PAGE_SESSIONS`].
    /// Implementations must not materialize the complete session set and must
    /// not touch `session_events`.
    ///
    /// # Errors
    ///
    /// Returns a semantic error for an invalid page request or a cursor that
    /// does not identify an existing session, and the adapter's
    /// source-preserving persistence error for operational failures or
    /// invalid persisted rows.
    ///
    /// The caller owns the deadline. Cancellation may be observed at any
    /// adapter await point; because this operation is read-only, it has no
    /// partial commit and leaves the repository unchanged. A successful page
    /// is ordered by ascending creation time and contains at most
    /// `page_sessions` summaries. Implementations must not block an async
    /// executor thread, must not detach work, and must release any
    /// transaction or guard before the returned future is dropped or
    /// completes.
    ///
    /// # Panics
    ///
    /// This operation must not panic for an invalid page request, an unknown
    /// cursor, malformed persisted row, persistence failure, deadline expiry,
    /// or cancellation.
    fn list_sessions<'a>(
        &'a self,
        after: Option<SessionId>,
        page_sessions: usize,
    ) -> BoxFuture<'a, Result<SessionListPage, Self::Error>>;

    /// Appends one event input and returns the resulting session.
    ///
    /// A successful append adds the next event in session sequence order and
    /// updates the corresponding projection. Implementations must describe
    /// whether the event and projection share one atomic commit; callers must
    /// reload after an uncertain result rather than assuming that a returned
    /// error means no change.
    ///
    /// # Errors
    ///
    /// Returns the adapter's source-preserving persistence error, including a
    /// missing session, invalid lifecycle transition, invalid event data, or
    /// operational failure. Implementations must preserve the distinction
    /// between semantic rejection and operational failure in their error type.
    ///
    /// The caller owns the deadline and cancellation policy. Implementations
    /// must observe cancellation at their asynchronous I/O points. Cancellation
    /// before an atomic commit must leave the prior committed prefix unchanged;
    /// cancellation during or after commit may leave the append uncertain, so
    /// callers must reload before retrying. Implementations must not block an
    /// async executor thread, detach work, or expose transaction/connection
    /// cleanup to the caller after the future is dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for an invalid session identifier, invalid
    /// event transition, persistence failure, deadline expiry, or cancellation.
    fn append<'a>(
        &'a self,
        session_id: SessionId,
        input: EventInput,
    ) -> BoxFuture<'a, Result<Session, Self::Error>>;

    /// Appends an idempotent command and returns its event and replay status.
    ///
    /// A first use commits the event and its idempotency record as one logical
    /// operation. Reusing the same request identifier and command identity
    /// returns the previously committed event without appending another event;
    /// reusing the identifier for a different command is a conflict. Successful
    /// new events retain ascending session sequence order.
    ///
    /// # Errors
    ///
    /// Returns a conflict when a request identifier is reused for a different
    /// command, or the adapter's source-preserving persistence error for a
    /// missing session, invalid event data, an inconsistent idempotency record,
    /// or an operational failure. An error does not by itself prove that no
    /// durable event or idempotency record was written.
    ///
    /// The caller owns the deadline and cancellation policy. Implementations
    /// must observe cancellation at their asynchronous I/O points. Cancellation
    /// before an atomic commit must roll back the event and idempotency record
    /// together; cancellation during or after commit may make the replay result
    /// uncertain. Callers must reload before retrying, using the request identity
    /// to make a retry safe. Implementations must not block an async executor
    /// thread, detach work, or leave transaction/connection cleanup to the
    /// caller after the future is dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for an invalid request identity, invalid
    /// event transition, inconsistent persisted idempotency data, persistence
    /// failure, deadline expiry, or cancellation.
    fn append_idempotent<'a>(
        &'a self,
        session_id: SessionId,
        key: IdempotencyKey,
        input: EventInput,
    ) -> BoxFuture<'a, Result<AppendResult, Self::Error>>;

    /// Atomically reserves an externally effectful execution attempt.
    ///
    /// The reservation is keyed by `session_id` and `key.request_id()` and
    /// binds the request to `key.command_identity()`. A matching prior
    /// reservation returns [`ExecutionAttemptReservation::Existing`]; callers
    /// must treat it as an uncertain prior effect and must not execute again.
    /// Reuse with another identity is a conflict.
    ///
    /// # Errors
    ///
    /// Returns the adapter's semantic missing-session, conflict, invalid-data,
    /// or operational error. An error racing with commit is uncertain; callers
    /// must retry this method with the same key before deciding whether external
    /// execution is permitted.
    ///
    /// The caller owns deadline and cancellation policy. The reservation is one
    /// atomic transaction: cancellation before commit leaves no reservation;
    /// cancellation racing with commit requires recovery by retrying the same
    /// key. Implementations must not block executor workers, detach work, or
    /// leave transaction cleanup to callers.
    ///
    /// # Panics
    ///
    /// This operation must not panic for missing sessions, identity conflicts,
    /// persistence failures, deadlines, or cancellation.
    fn reserve_execution_attempt<'a>(
        &'a self,
        session_id: SessionId,
        key: IdempotencyKey,
    ) -> BoxFuture<'a, Result<ExecutionAttemptReservation, Self::Error>>;

    /// Looks up the command identity reserved by a session request identifier.
    ///
    /// # Errors
    /// Returns the adapter's semantic corruption or operational read error.
    /// The caller owns the deadline. Cancellation is side-effect free; the
    /// adapter releases read transactions and performs no blocking executor
    /// work or detached cleanup. Results are scoped to the supplied session.
    ///
    /// # Panics
    /// Implementations must not panic for absent requests, malformed storage,
    /// deadline expiry, or cancellation.
    fn load_command_identity<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> BoxFuture<'a, Result<Option<CommandIdentity>, Self::Error>>;

    /// Loads a durable assistant response correlated to a message request.
    ///
    /// Implementations return `None` only when the session and originating
    /// request are valid but no assistant response has committed. A missing
    /// session, missing request, request belonging to a non-message command,
    /// duplicate response, or malformed correlation is a semantic error.
    ///
    /// # Errors
    ///
    /// Returns the adapter's source-preserving semantic error for an absent
    /// session or request, a request that does not identify a message, duplicate
    /// correlated responses, malformed persisted state, or operational failure.
    /// An error never authorizes treating the response as absent.
    ///
    /// The caller owns the deadline. This read is side-effect free and returns
    /// the response in canonical event order. Cancellation at an asynchronous
    /// I/O point leaves storage unchanged. Implementations must not block an
    /// executor thread or detach work, and must release transaction, connection,
    /// and lock resources when the returned future completes or is dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for missing or malformed state, duplicate
    /// correlation, operational failure, deadline expiry, or cancellation.
    fn load_assistant_response<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> BoxFuture<'a, Result<Option<LogEvent>, Self::Error>>;

    /// Atomically appends or replays one assistant response for a message request.
    ///
    /// The input must contain an assistant-response payload correlated to
    /// `request_id`. Implementations verify that the request durably identifies
    /// a message event, serialize concurrent callers, and return the first
    /// committed response on replay without appending another event.
    ///
    /// # Errors
    ///
    /// Returns the adapter's source-preserving error for an invalid payload,
    /// missing session or originating request, non-message correlation,
    /// malformed persisted state, semantic conflict, or operational failure.
    /// An error racing with commit does not prove that no response committed.
    ///
    /// The caller owns the deadline. The originating user event always precedes
    /// the assistant event, and concurrent matching calls converge on the first
    /// committed response. The response append is atomic: cancellation before
    /// commit leaves the prior prefix unchanged, while cancellation racing with
    /// commit makes the result uncertain and callers recover with
    /// [`Self::load_assistant_response`]. Implementations must not block an
    /// executor thread or detach work; transaction, connection, and lock cleanup
    /// remains owned by the returned future when it completes or is dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for invalid input, missing or malformed
    /// state, conflict, persistence failure, deadline expiry, or cancellation.
    fn append_assistant_response<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
        input: EventInput,
    ) -> BoxFuture<'a, Result<AppendResult, Self::Error>>;
}
