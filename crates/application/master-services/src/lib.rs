//! Application services for session lifecycle commands.
//!
//! [`MasterService`] owns an `Arc`-backed open repository port. The service
//! itself is cloneable without requiring the repository implementation to be
//! cloneable. Domain identifiers and command identities are semantic
//! newtypes; protocol/storage adapters perform explicit raw conversions.
#![forbid(unsafe_code)]

use event_log::{AssistantResponse, EventPayload, ExecutionResult};
use id_base::{ProjectId, RequestId};
use session::{
    CommandIdentity, CreateResult, EventInput, ExecutionAttemptReservation, IdempotencyKey,
    Session, SessionEventPage, SessionId, SessionRepository, SessionSnapshot,
};
use time_base::Timestamp;

error_base::define_error!(
    Error,
    ErrorKind,
    master_services_err {
        Repository,
        InvalidRequest,
        Entropy
    }
);

/// A cloneable application service over an open session repository.
pub struct MasterService<R> {
    repository: std::sync::Arc<R>,
}

impl<R> Clone for MasterService<R> {
    fn clone(&self) -> Self {
        Self {
            repository: std::sync::Arc::clone(&self.repository),
        }
    }
}

impl<R> std::fmt::Debug for MasterService<R> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MasterService")
            .field("repository", &"shared")
            .finish()
    }
}

impl<R> MasterService<R> {
    /// Wraps an open repository implementation in shared service state.
    pub fn new(repository: R) -> Self {
        Self {
            repository: std::sync::Arc::new(repository),
        }
    }

    /// Wraps an already shared repository implementation.
    pub fn from_shared(repository: std::sync::Arc<R>) -> Self {
        Self { repository }
    }
}

impl<R> MasterService<R>
where
    R: SessionRepository,
{
    /// Recovers a previously committed idempotent session creation.
    ///
    /// This lookup is intentionally available before generating candidate
    /// identifiers, so a retry of a committed request does not require entropy.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error for identity conflict,
    /// corrupt persisted state, or operational failure.
    ///
    /// The caller owns the deadline. This read-only operation preserves event
    /// order, leaves storage unchanged on cancellation, performs no blocking
    /// work itself, and retains no cleanup task after completion or cancellation.
    ///
    /// # Panics
    ///
    /// This method does not panic for conflicts, malformed storage, repository
    /// failure, deadline expiry, or cancellation.
    pub async fn created_session(
        &self,
        request_id: RequestId,
        command_identity: CommandIdentity,
    ) -> Result<Option<CreateResult>, Error> {
        self.repository
            .load_created(IdempotencyKey::new(request_id, command_identity))
            .await
            .map_err(repository_error)
    }

    /// Atomically creates or replays a session creation command.
    ///
    /// The repository rechecks the request inside its write boundary, so
    /// concurrent callers converge on one committed session. Cancellation
    /// before commit leaves no result; after an uncertain commit callers recover
    /// with [`Self::created_session`] using the same request and identity.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request error for invalid candidate state or a
    /// source-preserving repository error for conflicts and persistence failure.
    ///
    /// The caller owns the deadline. Session state, ordered initial events, and
    /// the replay mapping commit atomically. The method performs no blocking work
    /// itself, creates no detached task, and leaves cleanup to the repository
    /// future when cancelled.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid identifiers, conflicts, repository
    /// failure, deadline expiry, or cancellation.
    pub async fn start_session_command(
        &self,
        request_id: RequestId,
        command_identity: CommandIdentity,
        session_id: SessionId,
        project_id: ProjectId,
        created_at: Timestamp,
    ) -> Result<CreateResult, Error> {
        let session = Session::new(session_id, project_id, created_at).map_err(invalid_request)?;
        self.repository
            .create_idempotent(session, IdempotencyKey::new(request_id, command_identity))
            .await
            .map_err(repository_error)
    }

    /// Creates and persists a new session.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request or source-preserving repository error.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation is
    /// observed while awaiting the repository; before the repository commits,
    /// no service state is changed, while an adapter whose commit is already
    /// in progress may leave the create outcome uncertain. Reload the
    /// repository before retrying after cancellation or an operational error.
    /// This operation does not block an executor thread itself.
    pub async fn start_session(
        &self,
        session_id: SessionId,
        project_id: ProjectId,
        created_at: Timestamp,
    ) -> Result<SessionSnapshot, Error> {
        let session = Session::new(session_id, project_id, created_at).map_err(invalid_request)?;
        let snapshot = session.snapshot();
        self.repository
            .create(session)
            .await
            .map_err(repository_error)?;
        Ok(snapshot)
    }

    /// Creates and persists a new session and returns its initial event.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving invalid-request error when the initial
    /// session cannot be constructed, or a repository error when a session
    /// with this identifier already exists or persistence fails. No event is
    /// returned unless the create operation commits.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before repository commit leaves the database unchanged; cancellation
    /// during commit makes the durable outcome uncertain and callers must
    /// inspect the session before retrying. Creation is atomic, ordered, and
    /// this method does not detach work or retain cleanup after cancellation.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid identifiers, entropy failures,
    /// repository conflicts, I/O failures, deadline expiry, or cancellation.
    pub async fn start_session_event(
        &self,
        session_id: SessionId,
        project_id: ProjectId,
        created_at: Timestamp,
    ) -> Result<event_log::LogEvent, Error> {
        let session = Session::new(session_id, project_id, created_at).map_err(invalid_request)?;
        let event = session.events().first().cloned().ok_or_else(|| {
            master_services_err!(InvalidRequest, "new session has no initial event")
        })?;
        self.repository
            .create(session)
            .await
            .map_err(repository_error)?;
        Ok(event)
    }

    /// Loads a session projection.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request error when absent, or the repository's
    /// source-preserving error.
    ///
    /// This is a read-only operation. The caller owns the deadline; cancellation
    /// is observed while awaiting the repository and leaves no service-side
    /// mutation. No cleanup task is spawned.
    pub async fn session(&self, session_id: SessionId) -> Result<SessionSnapshot, Error> {
        let session = self
            .repository
            .load(session_id)
            .await
            .map_err(repository_error)?
            .ok_or_else(|| master_services_err!(InvalidRequest, "session does not exist"))?;
        Ok(session.snapshot())
    }

    /// Appends a message and returns the new projection.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error for an absent session,
    /// invalid lifecycle transition, or persistence failure.
    ///
    /// The caller owns the deadline and cancellation policy. The repository
    /// determines the commit boundary; cancellation before commit leaves the
    /// prior durable prefix intact, while cancellation during commit makes the
    /// outcome uncertain. Reload before retrying. Events are committed in
    /// session order and this method does not spawn detached work.
    pub async fn append_message(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<SessionSnapshot, Error> {
        self.append(
            session_id,
            EventInput::new(
                occurred_at,
                EventPayload::Message {
                    content: content.into(),
                },
            )
            .map_err(invalid_request)?,
        )
        .await
    }

    /// Appends a message and returns the resulting domain event.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error for an absent session,
    /// invalid lifecycle transition, or persistence failure.
    ///
    /// The caller owns the deadline. Cancellation is observed while awaiting
    /// the repository; the append has the repository's transaction/partial-
    /// commit semantics, so reload before retrying an uncertain operation.
    /// The returned event is the committed event and no background task is
    /// retained by the service.
    pub async fn append_message_event(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<event_log::LogEvent, Error> {
        self.append_event(
            session_id,
            EventInput::new(
                occurred_at,
                EventPayload::Message {
                    content: content.into(),
                },
            )
            .map_err(invalid_request)?,
        )
        .await
    }

    /// Appends an idempotent message command and returns its event/replay state.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error, including a conflict when
    /// the request identifier is reused for another command.
    ///
    /// The caller owns the deadline and cancellation policy. The repository
    /// serializes the request identifier and command identity: a completed
    /// retry replays the original event, while reuse with another identity is
    /// a conflict. Cancellation during commit leaves the result uncertain;
    /// reload before retrying. No detached task is created.
    pub async fn append_message_command(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<CommandOutcome, Error> {
        self.append_idempotent(
            session_id,
            IdempotencyKey::new(request_id, command_identity),
            EventInput::new(
                occurred_at,
                EventPayload::Message {
                    content: content.into(),
                },
            )
            .map_err(invalid_request)?,
        )
        .await
    }

    /// Loads a previously committed assistant response for a message request.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error when the session or message
    /// request is absent, the correlation is invalid, stored data is malformed,
    /// or an operational read fails. A successful `None` means the user event
    /// exists but its assistant response has not committed.
    ///
    /// The caller owns the deadline. This read-only operation observes
    /// cancellation at repository await points, preserves event ordering, does
    /// not block, and retains no cleanup task after completion or cancellation.
    ///
    /// # Panics
    ///
    /// This method does not panic for missing or malformed state, repository
    /// failure, deadline expiry, or cancellation.
    pub async fn assistant_response(
        &self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> Result<Option<event_log::LogEvent>, Error> {
        self.repository
            .load_assistant_response(session_id, request_id)
            .await
            .map_err(repository_error)
    }

    /// Loads a durable terminal execution result by request correlation.
    ///
    /// # Errors
    /// Returns a repository error for absent/malformed session state. This is
    /// read-only; cancellation at the repository await leaves state unchanged.
    ///
    /// # Panics
    /// This method does not panic for missing results or repository failures.
    pub async fn execution_result(
        &self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> Result<Option<event_log::LogEvent>, Error> {
        let session = self
            .repository
            .load(session_id)
            .await
            .map_err(repository_error)?
            .ok_or_else(|| master_services_err!(InvalidRequest, "session does not exist"))?;
        Ok(session.events().iter().find(|event| matches!(event.payload(), EventPayload::ExecutionResult(result) if result.request_id() == request_id)).cloned())
    }

    /// Returns the durable identity already reserved by a request identifier.
    /// This read-only preflight lets side-effecting services reject cross-command
    /// reuse before performing external work.
    pub async fn command_identity(
        &self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> Result<Option<CommandIdentity>, Error> {
        self.repository
            .load_command_identity(session_id, request_id)
            .await
            .map_err(repository_error)
    }

    /// Durably reserves an externally effectful execution attempt.
    ///
    /// `New` authorizes one process launch. `Existing` means a matching prior
    /// launch may have completed without a terminal event, so callers must
    /// return an uncertain outcome and must not launch again. A different
    /// identity for the same request is rejected as a repository conflict.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error for missing sessions,
    /// identity conflicts, corruption, or operational failure. A commit-racing
    /// cancellation/error is uncertain; retry this reservation with the same
    /// request and identity before launching any process.
    ///
    /// The caller owns deadlines and cancellation. Reservation is atomic and
    /// creates no task or background cleanup.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid state, persistence failure,
    /// deadlines, or cancellation.
    pub async fn reserve_execution_attempt(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
    ) -> Result<ExecutionAttemptReservation, Error> {
        self.repository
            .reserve_execution_attempt(
                session_id,
                IdempotencyKey::new(request_id, command_identity),
            )
            .await
            .map_err(repository_error)
    }

    /// Atomically commits or replays a terminal execution result.
    ///
    /// Callers must first obtain [`Self::reserve_execution_attempt`] with the
    /// same request and identity. The SQLite adapter rejects an unreserved
    /// terminal execution result so the durable reservation remains the sole
    /// authority for whether a process may launch.
    ///
    /// # Errors
    /// Returns invalid-request for malformed correlation and repository errors
    /// for conflicts or persistence failure. A conflicting request identity is
    /// rejected before append.
    ///
    /// Cancellation during the repository transaction creates an uncertain
    /// commit window; recover with [`Self::execution_result`]. No task is detached.
    ///
    /// # Panics
    /// This method does not panic for malformed input, conflict, or cancellation.
    pub async fn append_execution_result(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
        result: ExecutionResult,
    ) -> Result<CommandOutcome, Error> {
        if result.request_id() != request_id || result.command_identity() != command_identity {
            return Err(master_services_err!(
                InvalidRequest,
                "execution result correlation does not match its reservation"
            ));
        }
        self.append_idempotent(
            session_id,
            IdempotencyKey::new(request_id, command_identity),
            EventInput::new(occurred_at, EventPayload::ExecutionResult(result))
                .map_err(invalid_request)?,
        )
        .await
    }

    /// Atomically appends or replays a durable assistant response.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request error for an invalid response payload or a
    /// source-preserving repository error for absent/mismatched correlation,
    /// malformed state, conflict, or persistence failure.
    ///
    /// The caller owns the deadline. The repository verifies the originating
    /// message and serializes concurrent appends. Cancellation before commit
    /// leaves the prior prefix unchanged; cancellation racing with commit makes
    /// the result uncertain and callers recover with [`Self::assistant_response`].
    /// This method performs no blocking work and creates no detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid model content, correlation errors,
    /// repository failure, deadline expiry, or cancellation.
    pub async fn append_assistant_response(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<CommandOutcome, Error> {
        let response = AssistantResponse::try_new(request_id, content).map_err(|error| {
            master_services_err!(InvalidRequest, "assistant response is invalid", error,)
        })?;
        let result = self
            .repository
            .append_assistant_response(
                session_id,
                request_id,
                EventInput::new(occurred_at, EventPayload::AssistantResponse(response))
                    .map_err(invalid_request)?,
            )
            .await
            .map_err(repository_error)?;
        Ok(CommandOutcome::new(
            result.event().clone(),
            result.replayed(),
        ))
    }

    /// Appends a checkpoint and returns the new projection.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error for an absent session,
    /// invalid lifecycle transition, or persistence failure.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation is
    /// observed at the repository await; the repository's commit boundary
    /// controls whether the prior prefix or the new checkpoint is durable.
    /// Reload before retrying if completion is uncertain. The service creates
    /// no detached cleanup task.
    pub async fn create_checkpoint(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
        label: impl Into<String>,
    ) -> Result<SessionSnapshot, Error> {
        self.append(
            session_id,
            EventInput::new(
                occurred_at,
                EventPayload::Checkpoint {
                    label: label.into(),
                },
            )
            .map_err(invalid_request)?,
        )
        .await
    }

    /// Appends a checkpoint and returns the resulting domain event.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error for an absent session,
    /// invalid lifecycle transition, or persistence failure.
    ///
    /// The caller owns the deadline. Cancellation can occur while the
    /// repository is committing; reload before retrying an uncertain result.
    /// Events retain session ordering and no background work outlives this
    /// future.
    pub async fn create_checkpoint_event(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
        label: impl Into<String>,
    ) -> Result<event_log::LogEvent, Error> {
        self.append_event(
            session_id,
            EventInput::new(
                occurred_at,
                EventPayload::Checkpoint {
                    label: label.into(),
                },
            )
            .map_err(invalid_request)?,
        )
        .await
    }

    /// Appends an idempotent checkpoint command and returns its event/replay state.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error, including a conflict when
    /// the request identifier is reused for another command.
    ///
    /// The caller owns the deadline and cancellation policy. Request identity
    /// determines replay versus conflict. If cancellation races with commit,
    /// reload before retrying because the durable result is uncertain. No
    /// detached task is created.
    pub async fn create_checkpoint_command(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
        label: impl Into<String>,
    ) -> Result<CommandOutcome, Error> {
        self.append_idempotent(
            session_id,
            IdempotencyKey::new(request_id, command_identity),
            EventInput::new(
                occurred_at,
                EventPayload::Checkpoint {
                    label: label.into(),
                },
            )
            .map_err(invalid_request)?,
        )
        .await
    }

    /// Selects a configured model profile and returns its durable event.
    ///
    /// Reusing a request identifier with the same command identity replays the
    /// original selection; reusing it for another command is a conflict.
    pub async fn select_model_profile_command(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
        profile: impl Into<String>,
    ) -> Result<CommandOutcome, Error> {
        self.append_idempotent(
            session_id,
            IdempotencyKey::new(request_id, command_identity),
            EventInput::new(
                occurred_at,
                EventPayload::ModelProfileSelected {
                    profile: profile.into(),
                },
            )
            .map_err(invalid_request)?,
        )
        .await
    }

    /// Completes a session and returns the new projection.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error for an absent session,
    /// invalid lifecycle transition, or persistence failure.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation is
    /// observed while awaiting the repository; the session may already be
    /// completed if cancellation races with commit, so reload before retrying.
    /// The operation preserves event order and spawns no background work.
    pub async fn complete_session(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
    ) -> Result<SessionSnapshot, Error> {
        self.append(
            session_id,
            EventInput::new(occurred_at, EventPayload::SessionCompleted)
                .map_err(invalid_request)?,
        )
        .await
    }

    /// Completes a session and returns the resulting domain event.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error for an absent session,
    /// invalid lifecycle transition, or persistence failure.
    ///
    /// The caller owns the deadline. Cancellation during the repository
    /// commit leaves the completion outcome uncertain; reload before retrying.
    /// No task or cleanup work is detached from this future.
    pub async fn complete_session_event(
        &self,
        session_id: SessionId,
        occurred_at: Timestamp,
    ) -> Result<event_log::LogEvent, Error> {
        self.append_event(
            session_id,
            EventInput::new(occurred_at, EventPayload::SessionCompleted)
                .map_err(invalid_request)?,
        )
        .await
    }

    /// Completes an idempotent session command and returns its event/replay state.
    ///
    /// # Errors
    ///
    /// Returns a source-preserving repository error, including a conflict when
    /// the request identifier is reused for another command.
    ///
    /// The caller owns the deadline and cancellation policy. Request identity
    /// provides replay-or-conflict behavior. If cancellation races with the
    /// commit, reload before retrying because the durable outcome is uncertain.
    /// No detached task is created.
    pub async fn complete_session_command(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
    ) -> Result<CommandOutcome, Error> {
        self.append_idempotent(
            session_id,
            IdempotencyKey::new(request_id, command_identity),
            EventInput::new(occurred_at, EventPayload::SessionCompleted)
                .map_err(invalid_request)?,
        )
        .await
    }

    /// Loads a session's complete event history in sequence order.
    ///
    /// The caller owns the deadline and cancellation policy. This is read-only
    /// and cancellation leaves the repository unchanged, but the returned
    /// vector is materialized before this future completes. No background task
    /// or cleanup obligation is retained by the service.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request error when the session does not exist or a
    /// source-preserving repository error.
    pub async fn events(&self, session_id: SessionId) -> Result<Vec<event_log::LogEvent>, Error> {
        let session = self
            .repository
            .load(session_id)
            .await
            .map_err(repository_error)?
            .ok_or_else(|| master_services_err!(InvalidRequest, "session does not exist"))?;
        Ok(session.events().to_vec())
    }

    /// Loads one bounded, ordered event page for history synchronization.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request error when the session is absent, or the
    /// repository's source-preserving error for invalid cursors, invalid page
    /// sizes, malformed rows, and operational failures.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation is
    /// observed while awaiting the repository and leaves this read-only
    /// service operation without a partial commit or service-side mutation.
    /// Results are returned in ascending event-sequence order and are bounded
    /// by `page_events`; this method does not block an executor thread or
    /// retain cleanup work after cancellation.
    pub async fn event_page(
        &self,
        session_id: SessionId,
        next_sequence: u64,
        page_events: usize,
    ) -> Result<SessionEventPage, Error> {
        self.repository
            .load_page(session_id, next_sequence, page_events)
            .await
            .map_err(repository_error)?
            .ok_or_else(|| master_services_err!(InvalidRequest, "session does not exist"))
    }

    /// Lists sessions ordered by ascending creation time, bounded and
    /// cursor-paginated.
    ///
    /// # Errors
    ///
    /// Returns the repository's source-preserving error for an unknown cursor,
    /// invalid page size, malformed rows, or operational failure.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation is
    /// observed while awaiting the repository and leaves this read-only
    /// service operation without a partial commit or service-side mutation.
    /// This method does not block an executor thread or retain cleanup work
    /// after cancellation.
    pub async fn list_sessions(
        &self,
        after: Option<SessionId>,
        page_sessions: usize,
    ) -> Result<session::SessionListPage, Error> {
        self.repository
            .list_sessions(after, page_sessions)
            .await
            .map_err(repository_error)
    }

    async fn append(
        &self,
        session_id: SessionId,
        input: EventInput,
    ) -> Result<SessionSnapshot, Error> {
        let session = self
            .repository
            .append(session_id, input)
            .await
            .map_err(repository_error)?;
        Ok(session.snapshot())
    }

    async fn append_event(
        &self,
        session_id: SessionId,
        input: EventInput,
    ) -> Result<event_log::LogEvent, Error> {
        let session = self
            .repository
            .append(session_id, input)
            .await
            .map_err(repository_error)?;
        session
            .events()
            .last()
            .cloned()
            .ok_or_else(|| master_services_err!(Repository, "repository returned an empty session"))
    }

    async fn append_idempotent(
        &self,
        session_id: SessionId,
        key: IdempotencyKey,
        input: EventInput,
    ) -> Result<CommandOutcome, Error> {
        let result = self
            .repository
            .append_idempotent(session_id, key, input)
            .await
            .map_err(repository_error)?;
        Ok(CommandOutcome::new(
            result.event().clone(),
            result.replayed(),
        ))
    }
}

/// The event and replay status returned by an idempotent command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandOutcome {
    event: event_log::LogEvent,
    replayed: bool,
}

impl CommandOutcome {
    fn new(event: event_log::LogEvent, replayed: bool) -> Self {
        Self { event, replayed }
    }

    /// Returns the event associated with the command.
    pub fn event(&self) -> &event_log::LogEvent {
        &self.event
    }

    /// Reports whether this command replayed an existing result.
    pub const fn replayed(&self) -> bool {
        self.replayed
    }
}

fn invalid_request(error: session::Error) -> Error {
    if error.kind() == session::ErrorKind::Entropy {
        master_services_err!(Entropy, "session identifier generation failed", error,)
    } else {
        master_services_err!(InvalidRequest, "session request is invalid", error,)
    }
}

fn repository_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    master_services_err!(Repository, "session repository operation failed", error,)
}

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;
    use base::BoxFuture;
    use session::MAX_SESSION_EVENT_PAGE_EVENTS;
    use std::collections::HashMap;
    use std::sync::Mutex;

    type StoredIdempotencyKey = (SessionId, RequestId);

    #[derive(Default)]
    struct MemoryRepository {
        session: Mutex<Option<Session>>,
        creation: Mutex<Option<(RequestId, CommandIdentity)>>,
        idempotency: Mutex<HashMap<StoredIdempotencyKey, (CommandIdentity, u64)>>,
        execution_attempts: Mutex<HashMap<StoredIdempotencyKey, CommandIdentity>>,
    }

    impl SessionRepository for MemoryRepository {
        type Error = std::io::Error;

        fn create<'a>(&'a self, session: Session) -> BoxFuture<'a, Result<(), Self::Error>> {
            Box::pin(async move {
                let mut stored = self.session.lock().unwrap();
                if stored.is_some() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "session exists",
                    ));
                }
                *stored = Some(session);
                Ok(())
            })
        }

        fn load_created<'a>(
            &'a self,
            key: IdempotencyKey,
        ) -> BoxFuture<'a, Result<Option<CreateResult>, Self::Error>> {
            Box::pin(async move {
                let creation = self.creation.lock().unwrap();
                let Some((request_id, identity)) = *creation else {
                    return Ok(None);
                };
                if request_id != key.request_id() || identity != key.command_identity() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "session creation request conflict",
                    ));
                }
                let session = self
                    .session
                    .lock()
                    .unwrap()
                    .clone()
                    .ok_or_else(|| std::io::Error::other("created session missing"))?;
                Ok(Some(CreateResult::new(session, true)))
            })
        }

        fn create_idempotent<'a>(
            &'a self,
            session: Session,
            key: IdempotencyKey,
        ) -> BoxFuture<'a, Result<CreateResult, Self::Error>> {
            Box::pin(async move {
                let mut creation = self.creation.lock().unwrap();
                let mut stored = self.session.lock().unwrap();
                if let Some((request_id, identity)) = *creation {
                    if request_id != key.request_id() || identity != key.command_identity() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::AlreadyExists,
                            "session creation request conflict",
                        ));
                    }
                    return stored
                        .clone()
                        .map(|session| CreateResult::new(session, true))
                        .ok_or_else(|| std::io::Error::other("created session missing"));
                }
                if stored.is_some() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "session exists",
                    ));
                }
                *stored = Some(session.clone());
                *creation = Some((key.request_id(), key.command_identity()));
                Ok(CreateResult::new(session, false))
            })
        }

        fn load<'a>(
            &'a self,
            _session_id: SessionId,
        ) -> BoxFuture<'a, Result<Option<Session>, Self::Error>> {
            Box::pin(async move { Ok(self.session.lock().unwrap().clone()) })
        }

        fn load_page<'a>(
            &'a self,
            _session_id: SessionId,
            next_sequence: u64,
            page_events: usize,
        ) -> BoxFuture<'a, Result<Option<SessionEventPage>, Self::Error>> {
            Box::pin(async move {
                if next_sequence == 0
                    || page_events == 0
                    || page_events > MAX_SESSION_EVENT_PAGE_EVENTS
                {
                    return Err(std::io::Error::other("invalid event page request"));
                }
                let session = self.session.lock().unwrap();
                let Some(session) = session.as_ref() else {
                    return Ok(None);
                };
                let events = session.events();
                let persisted_last_sequence = events.last().map_or(0, |event| event.sequence());
                let persisted_end = persisted_last_sequence
                    .checked_add(1)
                    .ok_or_else(|| std::io::Error::other("event sequence overflowed"))?;
                if next_sequence > persisted_end {
                    return Err(std::io::Error::other("event page cursor is ahead"));
                }
                let cursor_hash = if next_sequence == 1 {
                    None
                } else {
                    events
                        .get((next_sequence - 2) as usize)
                        .map(event_log::LogEvent::hash)
                };
                let start = (next_sequence - 1) as usize;
                let mut page_events_vec: Vec<_> = events.iter().skip(start).cloned().collect();
                let has_more = page_events_vec.len() > page_events;
                if has_more {
                    page_events_vec.truncate(page_events);
                }
                SessionEventPage::new(
                    page_events_vec,
                    persisted_last_sequence,
                    cursor_hash,
                    has_more,
                )
                .map(Some)
                .map_err(std::io::Error::other)
            })
        }

        fn list_sessions<'a>(
            &'a self,
            _after: Option<SessionId>,
            _page_sessions: usize,
        ) -> BoxFuture<'a, Result<session::SessionListPage, Self::Error>> {
            Box::pin(async move {
                session::SessionListPage::new(Vec::new(), false).map_err(std::io::Error::other)
            })
        }

        fn append<'a>(
            &'a self,
            _session_id: SessionId,
            input: EventInput,
        ) -> BoxFuture<'a, Result<Session, Self::Error>> {
            Box::pin(async move {
                let mut stored = self.session.lock().unwrap();
                let session = stored.as_mut().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::NotFound, "session missing")
                })?;
                session.append(input).map_err(std::io::Error::other)?;
                Ok(session.clone())
            })
        }

        fn append_idempotent<'a>(
            &'a self,
            session_id: SessionId,
            key: IdempotencyKey,
            input: EventInput,
        ) -> BoxFuture<'a, Result<session::AppendResult, Self::Error>> {
            Box::pin(async move {
                let mut stored = self.session.lock().unwrap();
                let session = stored.as_mut().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::NotFound, "session missing")
                })?;
                let mut idempotency = self.idempotency.lock().unwrap();
                if let Some((identity, sequence)) = idempotency.get(&(session_id, key.request_id()))
                {
                    if *identity != key.command_identity() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::AlreadyExists,
                            "request ID was reused for a different command",
                        ));
                    }
                    let event = session
                        .events()
                        .iter()
                        .find(|event| event.sequence() == *sequence)
                        .cloned()
                        .ok_or_else(|| std::io::Error::other("idempotency event missing"))?;
                    return Ok(session::AppendResult::new(session.clone(), event, true));
                }
                let before = session.events().len();
                session.append(input).map_err(std::io::Error::other)?;
                let event = session.events().last().cloned().unwrap();
                if event.sequence() != (before as u64) + 1 {
                    return Err(std::io::Error::other("unexpected event sequence"));
                }
                idempotency.insert(
                    (session_id, key.request_id()),
                    (key.command_identity(), event.sequence()),
                );
                Ok(session::AppendResult::new(session.clone(), event, false))
            })
        }

        fn reserve_execution_attempt<'a>(
            &'a self,
            session_id: SessionId,
            key: IdempotencyKey,
        ) -> BoxFuture<'a, Result<ExecutionAttemptReservation, Self::Error>> {
            Box::pin(async move {
                if self.session.lock().unwrap().is_none() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "session missing",
                    ));
                }
                let request = (session_id, key.request_id());
                if self.idempotency.lock().unwrap().contains_key(&request) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "execution request already has a committed command",
                    ));
                }
                let mut attempts = self.execution_attempts.lock().unwrap();
                match attempts.get(&request) {
                    Some(identity) if *identity == key.command_identity() => {
                        Ok(ExecutionAttemptReservation::Existing)
                    }
                    Some(_) => Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "execution request was reused for a different command",
                    )),
                    None => {
                        attempts.insert(request, key.command_identity());
                        Ok(ExecutionAttemptReservation::New)
                    }
                }
            })
        }

        fn load_command_identity<'a>(
            &'a self,
            session_id: SessionId,
            request_id: RequestId,
        ) -> BoxFuture<'a, Result<Option<CommandIdentity>, Self::Error>> {
            Box::pin(async move {
                Ok(self
                    .idempotency
                    .lock()
                    .unwrap()
                    .get(&(session_id, request_id))
                    .map(|value| value.0))
            })
        }

        fn load_assistant_response<'a>(
            &'a self,
            session_id: SessionId,
            request_id: RequestId,
        ) -> BoxFuture<'a, Result<Option<event_log::LogEvent>, Self::Error>> {
            Box::pin(async move {
                let stored = self.session.lock().unwrap();
                let session = stored.as_ref().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::NotFound, "session missing")
                })?;
                if !self
                    .idempotency
                    .lock()
                    .unwrap()
                    .contains_key(&(session_id, request_id))
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "message request missing",
                    ));
                }
                Ok(session
                    .events()
                    .iter()
                    .find(|event| {
                        matches!(
                            event.payload(),
                            EventPayload::AssistantResponse(response)
                                if response.request_id() == request_id
                        )
                    })
                    .cloned())
            })
        }

        fn append_assistant_response<'a>(
            &'a self,
            session_id: SessionId,
            request_id: RequestId,
            input: EventInput,
        ) -> BoxFuture<'a, Result<session::AppendResult, Self::Error>> {
            Box::pin(async move {
                let mut stored = self.session.lock().unwrap();
                let session = stored.as_mut().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::NotFound, "session missing")
                })?;
                if !self
                    .idempotency
                    .lock()
                    .unwrap()
                    .contains_key(&(session_id, request_id))
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "message request missing",
                    ));
                }
                if let Some(event) = session
                    .events()
                    .iter()
                    .find(|event| {
                        matches!(
                            event.payload(),
                            EventPayload::AssistantResponse(response)
                                if response.request_id() == request_id
                        )
                    })
                    .cloned()
                {
                    return Ok(session::AppendResult::new(session.clone(), event, true));
                }
                let event = session.append(input).map_err(std::io::Error::other)?;
                Ok(session::AppendResult::new(session.clone(), event, false))
            })
        }
    }

    #[runtime_base::tokio::test]
    async fn orchestrates_session_creation_and_events_through_port() {
        let service = MasterService::new(MemoryRepository::default());
        let session_id = SessionId::new().unwrap();
        let snapshot = service
            .start_session(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(snapshot.event_count(), 1);

        let snapshot = service
            .append_message(
                session_id,
                Timestamp::from_unix_timestamp(2).unwrap(),
                "hello",
            )
            .await
            .unwrap();
        assert_eq!(snapshot.event_count(), 2);
        let snapshot = service
            .create_checkpoint(
                session_id,
                Timestamp::from_unix_timestamp(3).unwrap(),
                "safe",
            )
            .await
            .unwrap();

        assert_eq!(snapshot.event_count(), 3);
        assert_eq!(snapshot.messages(), ["hello"]);
        assert_eq!(snapshot.checkpoints().first().unwrap().label(), "safe");

        let page = service.event_page(session_id, 2, 2).await.unwrap();
        assert_eq!(
            page.events()
                .iter()
                .map(event_log::LogEvent::sequence)
                .collect::<Vec<_>>(),
            [2, 3]
        );
        assert!(!page.has_more());
        assert_eq!(page.persisted_last_sequence(), 3);
    }

    #[runtime_base::tokio::test]
    async fn execution_attempt_reservation_returns_existing_without_authorizing_a_rerun() {
        let service = MasterService::new(MemoryRepository::default());
        let session_id = SessionId::new().unwrap();
        service
            .start_session(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .await
            .unwrap();
        let request_id = RequestId::new().unwrap();
        let identity = CommandIdentity::from_bytes([2; 32]);
        assert_eq!(
            service
                .reserve_execution_attempt(session_id, request_id, identity)
                .await
                .unwrap(),
            ExecutionAttemptReservation::New
        );
        assert_eq!(
            service
                .reserve_execution_attempt(session_id, request_id, identity)
                .await
                .unwrap(),
            ExecutionAttemptReservation::Existing
        );
        let _conflict = service
            .reserve_execution_attempt(session_id, request_id, CommandIdentity::from_bytes([3; 32]))
            .await
            .unwrap_err();

        let mismatched_result = ExecutionResult::try_new(
            RequestId::new().unwrap(),
            CommandIdentity::from_bytes([3; 32]),
            event_log::ExecutionOutcome::Exited { code: Some(0) },
            None,
            None,
            false,
            false,
        )
        .unwrap();
        let error = service
            .append_execution_result(
                session_id,
                request_id,
                identity,
                Timestamp::from_unix_timestamp(2).unwrap(),
                mismatched_result,
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    }

    #[runtime_base::tokio::test]
    async fn model_profile_selection_command_is_idempotent() {
        let service = MasterService::new(MemoryRepository::default());
        let session_id = SessionId::new().unwrap();
        service
            .start_session(
                session_id,
                ProjectId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
            )
            .await
            .unwrap();
        let request_id = RequestId::new().unwrap();
        let identity = CommandIdentity::from_bytes([1; 32]);
        let first = service
            .select_model_profile_command(
                session_id,
                request_id,
                identity,
                Timestamp::from_unix_timestamp(2).unwrap(),
                "primary",
            )
            .await
            .unwrap();
        let replay = service
            .select_model_profile_command(
                session_id,
                request_id,
                identity,
                Timestamp::from_unix_timestamp(3).unwrap(),
                "primary",
            )
            .await
            .unwrap();
        assert!(!first.replayed());
        assert!(replay.replayed());
        assert_eq!(first.event(), replay.event());
    }
}
