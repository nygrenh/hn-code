//! [`QueueService`]: the application boundary for the durable command queue.
//!
//! This is the sole caller of [`QueueRepository`] transitions in this crate.
//! It translates message and execute request DTOs into validated
//! [`QueueItemPayload`]s, and composes an owned [`MasterService`] to append
//! the durable session event a claimed item's terminal outcome links to.
//! Queue state (order, leases, revisions) and session history (the immutable
//! event log) are separate stores; this service is the only place that
//! reaches across both.
use crate::prelude::*;
use crate::{invalid_request, repository_error};
use event_log::ExecutionResult;
use id_base::{CommandIdentity, RequestId};
use session::{
    IdempotencyKey, QueueChange, QueueChangeSequence, QueueChangesResult, QueueClaim,
    QueueCompletionOutcome, QueueEditOperation, QueueEnqueueRequest, QueueEnqueueResult,
    QueueExecutePayload, QueueItemId, QueueItemPayload, QueueLeaseFence, QueueListPage,
    QueueMoveAnchor, QueuePosition, QueueRepository, QueueRepositoryErrorKind, QueueRevision,
    QueueWorkerId, SessionId, SessionRepository,
};
use std::collections::BTreeMap;
use time_base::Timestamp;

/// A cloneable application service composing an open queue repository port
/// with a [`MasterService`] over an open session repository port.
///
/// Both ports are `Arc`-backed; cloning this service is cheap and shares the
/// underlying repositories. Downstream callers (the queue worker, in a later
/// unit) must use this service exclusively for queue transitions and their
/// linked terminal session events, rather than calling [`QueueRepository`]
/// or [`SessionRepository`] directly.
pub struct QueueService<Q, R> {
    queue: std::sync::Arc<Q>,
    sessions: MasterService<R>,
}

impl<Q, R> Clone for QueueService<Q, R> {
    fn clone(&self) -> Self {
        Self {
            queue: std::sync::Arc::clone(&self.queue),
            sessions: self.sessions.clone(),
        }
    }
}

impl<Q, R> std::fmt::Debug for QueueService<Q, R> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("QueueService")
            .field("queue", &"shared")
            .field("sessions", &"shared")
            .finish()
    }
}

impl<Q, R> QueueService<Q, R> {
    /// Wraps an open queue repository and an already-constructed session
    /// service in shared service state.
    pub fn new(queue: Q, sessions: MasterService<R>) -> Self {
        Self {
            queue: std::sync::Arc::new(queue),
            sessions,
        }
    }

    /// Wraps an already shared queue repository implementation.
    pub fn from_shared(queue: std::sync::Arc<Q>, sessions: MasterService<R>) -> Self {
        Self { queue, sessions }
    }
}

impl<Q, R> QueueService<Q, R>
where
    Q: QueueRepository,
    R: SessionRepository,
{
    /// Validates and idempotently enqueues a message command.
    ///
    /// Builds a [`QueueItemPayload::message`] and a fresh [`QueueItemId`],
    /// and delegates to [`QueueRepository::enqueue_or_load`]. Admission is
    /// effect-free: the user event is appended only after the worker claims
    /// the item. Reusing `request_id` with the same `command_identity`
    /// replays the original queue item without inserting another one.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request error for an empty or oversized message,
    /// an entropy error if a fresh item identifier cannot be generated, the
    /// session repository's source-preserving error for the message append,
    /// or the queue repository's source-preserving error for an identity
    /// conflict or operational failure.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before either commit leaves the corresponding store unchanged;
    /// cancellation during or after either commit may make that store's
    /// result uncertain, so callers retry with the same request identifier
    /// and command identity rather than assume failure. This method
    /// performs no blocking work and creates no detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid input, identity conflicts,
    /// repository failure, deadline expiry, or cancellation.
    pub async fn enqueue_message(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<QueueEnqueueResult, Error> {
        let _ = occurred_at;
        let content = content.into();
        let payload = QueueItemPayload::message(content).map_err(invalid_request)?;
        self.enqueue(session_id, request_id, command_identity, payload)
            .await
    }

    /// Validates and idempotently enqueues a direct execution command.
    ///
    /// Builds a validated [`QueueExecutePayload`] and a fresh
    /// [`QueueItemId`], then delegates to
    /// [`QueueRepository::enqueue_or_load`]. Field bounds mirror
    /// `Command::Execute`'s protocol validation; no secret is accepted or
    /// stored.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request error for a payload that fails
    /// [`QueueExecutePayload::try_new`]'s bounds, an entropy error if a
    /// fresh item identifier cannot be generated, or the repository's
    /// source-preserving error for an identity conflict or operational
    /// failure.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or
    /// after commit may make the result uncertain, so callers retry with the
    /// same request identifier and command identity rather than assume
    /// failure. This method performs no blocking work and creates no
    /// detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid input, identity conflicts,
    /// repository failure, deadline expiry, or cancellation.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the validated wire shape exactly"
    )]
    pub async fn enqueue_execute(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        workspace: impl Into<String>,
        revision: impl Into<String>,
        program: impl Into<String>,
        arguments: Vec<String>,
        directory: Option<String>,
        environment: BTreeMap<String, String>,
        timeout_ms: u64,
        output_limit: usize,
    ) -> Result<QueueEnqueueResult, Error> {
        let payload = QueueItemPayload::Execute(
            QueueExecutePayload::try_new(
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            )
            .map_err(invalid_request)?,
        );
        self.enqueue(session_id, request_id, command_identity, payload)
            .await
    }

    /// Validates and idempotently enqueues a checkpoint command.
    pub async fn enqueue_checkpoint(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        label: impl Into<String>,
    ) -> Result<QueueEnqueueResult, Error> {
        let payload = QueueItemPayload::create_checkpoint(label).map_err(invalid_request)?;
        self.enqueue(session_id, request_id, command_identity, payload)
            .await
    }

    /// Idempotently enqueues session completion without mutating session state.
    pub async fn enqueue_complete_session(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
    ) -> Result<QueueEnqueueResult, Error> {
        self.enqueue(
            session_id,
            request_id,
            command_identity,
            QueueItemPayload::complete_session(),
        )
        .await
    }

    /// Validates and idempotently enqueues model-profile selection.
    pub async fn enqueue_select_model_profile(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        profile: impl Into<String>,
    ) -> Result<QueueEnqueueResult, Error> {
        let payload = QueueItemPayload::select_model_profile(profile).map_err(invalid_request)?;
        self.enqueue(session_id, request_id, command_identity, payload)
            .await
    }

    async fn enqueue(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        payload: QueueItemPayload,
    ) -> Result<QueueEnqueueResult, Error> {
        let item_id = QueueItemId::new().map_err(invalid_request)?;
        let request = QueueEnqueueRequest::new(item_id, session_id, payload);
        let result = self
            .queue
            .enqueue_or_load(IdempotencyKey::new(request_id, command_identity), request)
            .await;
        result.map_err(|error| match Q::classify_error(&error) {
            QueueRepositoryErrorKind::Capacity => {
                master_services_err!(Resource, "queue capacity exceeded", error)
            }
            QueueRepositoryErrorKind::Other => repository_error(error),
        })
    }

    /// Lists queue items ordered by ascending `(position, item_id)`, bounded
    /// and cursor-paginated.
    ///
    /// A thin pass-through to [`QueueRepository::list`]; see its
    /// documentation for cursor and page-size semantics.
    ///
    /// # Errors
    ///
    /// Returns the repository's source-preserving error for an invalid page
    /// request, an unknown cursor, a malformed persisted row, or an
    /// operational failure.
    ///
    /// The caller owns the deadline. This read-only operation leaves the
    /// queue unchanged on cancellation, performs no blocking work, and
    /// retains no cleanup task after completion or cancellation.
    ///
    /// # Panics
    ///
    /// This method does not panic for an invalid page request, an unknown
    /// cursor, repository failure, deadline expiry, or cancellation.
    pub async fn list(
        &self,
        after: Option<QueueItemId>,
        page_items: usize,
    ) -> Result<QueueListPage, Error> {
        self.queue
            .list(after, page_items)
            .await
            .map_err(repository_error)
    }

    /// Loads the bounded payload-bearing detail for one queue item.
    pub async fn load_detail(
        &self,
        item_id: QueueItemId,
    ) -> Result<Option<session::QueueItemDetail>, Error> {
        self.queue
            .load_detail(item_id)
            .await
            .map_err(repository_error)
    }

    /// Repositions a queued item under optimistic revision preconditions.
    ///
    /// # Errors
    ///
    /// Returns the repository's typed conflict when either expected
    /// revision is stale, a semantic error when the item is missing or not
    /// queued, or its source-preserving operational error otherwise.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or
    /// after commit may make the result uncertain, so callers re-list before
    /// retrying rather than assume failure. This method performs no
    /// blocking work and creates no detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for a missing item, stale revisions,
    /// repository failure, deadline expiry, or cancellation.
    pub async fn move_item_relative(
        &self,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        anchor: QueueMoveAnchor,
    ) -> Result<QueueChange, Error> {
        self.apply_edit(
            item_id,
            expected_queue_revision,
            expected_item_revision,
            QueueEditOperation::MoveRelative { anchor },
        )
        .await
    }

    pub async fn move_item(
        &self,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        position: QueuePosition,
    ) -> Result<QueueChange, Error> {
        self.apply_edit(
            item_id,
            expected_queue_revision,
            expected_item_revision,
            QueueEditOperation::Move { position },
        )
        .await
    }

    /// Replaces a queued item's payload under optimistic revision
    /// preconditions. The item is validated as a fresh message or execute
    /// payload before this call; its kind may differ from the original.
    ///
    /// # Errors
    ///
    /// Returns the repository's typed conflict when either expected
    /// revision is stale, a semantic error when the item is missing, not
    /// queued, or the replacement is rejected, or its source-preserving
    /// operational error otherwise.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or
    /// after commit may make the result uncertain, so callers re-list before
    /// retrying rather than assume failure. This method performs no
    /// blocking work and creates no detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for a missing item, stale revisions, an
    /// invalid payload, repository failure, deadline expiry, or
    /// cancellation.
    pub async fn replace_item(
        &self,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        payload: QueueItemPayload,
    ) -> Result<QueueChange, Error> {
        self.apply_edit(
            item_id,
            expected_queue_revision,
            expected_item_revision,
            QueueEditOperation::Replace { payload },
        )
        .await
    }

    /// Cancels a queued item under optimistic revision preconditions. Only
    /// an item that has never been claimed can be cancelled.
    ///
    /// # Errors
    ///
    /// Returns the repository's typed conflict when either expected
    /// revision is stale, a semantic error when the item is missing or not
    /// queued (including already claimed or terminal), or its
    /// source-preserving operational error otherwise.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or
    /// after commit may make the result uncertain, so callers re-list before
    /// retrying rather than assume failure. This method performs no
    /// blocking work and creates no detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for a missing item, stale revisions,
    /// repository failure, deadline expiry, or cancellation.
    pub async fn cancel_item(
        &self,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
    ) -> Result<QueueChange, Error> {
        self.apply_edit(
            item_id,
            expected_queue_revision,
            expected_item_revision,
            QueueEditOperation::Cancel,
        )
        .await
    }

    pub async fn move_relative_item_idempotent(
        &self,
        key: IdempotencyKey,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        anchor: QueueMoveAnchor,
    ) -> Result<QueueChange, Error> {
        self.apply_edit_idempotent(
            key,
            item_id,
            expected_queue_revision,
            expected_item_revision,
            QueueEditOperation::MoveRelative { anchor },
        )
        .await
    }

    pub async fn move_item_idempotent(
        &self,
        key: IdempotencyKey,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        position: QueuePosition,
    ) -> Result<QueueChange, Error> {
        self.apply_edit_idempotent(
            key,
            item_id,
            expected_queue_revision,
            expected_item_revision,
            QueueEditOperation::Move { position },
        )
        .await
    }

    pub async fn replace_item_idempotent(
        &self,
        key: IdempotencyKey,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        payload: QueueItemPayload,
    ) -> Result<QueueChange, Error> {
        self.apply_edit_idempotent(
            key,
            item_id,
            expected_queue_revision,
            expected_item_revision,
            QueueEditOperation::Replace { payload },
        )
        .await
    }

    pub async fn cancel_item_idempotent(
        &self,
        key: IdempotencyKey,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
    ) -> Result<QueueChange, Error> {
        self.apply_edit_idempotent(
            key,
            item_id,
            expected_queue_revision,
            expected_item_revision,
            QueueEditOperation::Cancel,
        )
        .await
    }

    async fn apply_edit(
        &self,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        operation: QueueEditOperation,
    ) -> Result<QueueChange, Error> {
        self.queue
            .apply_edit(
                item_id,
                expected_queue_revision,
                expected_item_revision,
                operation,
            )
            .await
            .map_err(repository_error)
    }

    async fn apply_edit_idempotent(
        &self,
        key: IdempotencyKey,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        operation: QueueEditOperation,
    ) -> Result<QueueChange, Error> {
        self.queue
            .apply_edit_idempotent(
                key,
                item_id,
                expected_queue_revision,
                expected_item_revision,
                operation,
            )
            .await
            .map_err(repository_error)
    }

    /// Acquires the durable singleton worker lease for this database.
    pub async fn acquire_worker(
        &self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> Result<Option<session::QueueWorkerLease>, Error> {
        self.queue
            .acquire_worker(worker_id, lease_until)
            .await
            .map_err(repository_error)
    }

    /// Reads the current worker lease without acquiring or renewing it.
    /// Diagnostic only; see [`QueueRepository::peek_worker_lease`].
    pub async fn peek_worker_lease(&self) -> Result<Option<session::QueueWorkerLease>, Error> {
        self.queue
            .peek_worker_lease()
            .await
            .map_err(repository_error)
    }

    /// Releases a durable worker lease fenced against stale owners.
    pub async fn release_worker(&self, lease: session::QueueWorkerLease) -> Result<(), Error> {
        self.queue
            .release_worker(lease)
            .await
            .map_err(repository_error)
    }

    /// Claims the queue head for the single active worker.
    ///
    /// A thin pass-through to [`QueueRepository::claim_next`]. Callers must
    /// hold the returned claim's fence for the matching
    /// [`Self::complete_message`], [`Self::complete_execution`],
    /// [`Self::fail_claim`], or [`Self::mark_claim_unknown`] call; a stale
    /// fence is rejected there rather than here.
    ///
    /// # Errors
    ///
    /// Returns the repository's source-preserving error for an operational
    /// failure or invalid persisted row.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or
    /// after commit may leave an uncertain claim, recovered later by
    /// [`Self::recover_expired_claims`]. This method performs no blocking
    /// work and creates no detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for an empty queue, repository failure,
    /// deadline expiry, or cancellation.
    pub async fn claim_next(
        &self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> Result<Option<QueueClaim>, Error> {
        self.queue
            .claim_next(worker_id, lease_until)
            .await
            .map_err(repository_error)
    }

    /// Durably reserves an externally effectful execution attempt for a
    /// claimed execute item, before the worker launches any process.
    ///
    /// A thin pass-through to [`MasterService::reserve_execution_attempt`],
    /// exposed here so a queue worker never calls the session repository's
    /// execution-attempt reservation directly. `New` authorizes one process
    /// launch; `Existing` means a matching prior launch may have completed
    /// without a terminal event, so the worker must not launch again and
    /// should call [`Self::mark_claim_unknown`] instead.
    ///
    /// # Errors
    ///
    /// See [`MasterService::reserve_execution_attempt`].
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
    ) -> Result<session::ExecutionAttemptReservation, Error> {
        self.sessions
            .reserve_execution_attempt(session_id, request_id, command_identity)
            .await
    }

    /// Appends a claimed message's user event exactly once before generation.
    pub async fn append_queued_message(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<(), Error> {
        self.sessions
            .append_message_command(
                session_id,
                request_id,
                command_identity,
                occurred_at,
                content,
            )
            .await
            .map(|_| ())
    }

    /// Records a successful message outcome: appends the durable assistant
    /// response event, then completes the claim as
    /// [`QueueCompletionOutcome::Succeeded`] linking that event.
    ///
    /// Callers must hold the active claim's `fence` from [`Self::claim_next`].
    /// Requires the originating message event from [`Self::enqueue_message`]
    /// to already exist under `(session_id, request_id)`. The session append
    /// happens first; if the queue completion is then rejected for a stale
    /// fence, the assistant response event remains durable and idempotent
    /// under `(session_id, request_id)`, so a retried completion (once the
    /// caller has re-established which claim is active) does not duplicate
    /// it.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request error for an invalid response payload, the
    /// session repository's source-preserving error for the assistant
    /// response append, or the queue repository's typed conflict for a stale
    /// or superseded fence and its source-preserving error otherwise.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before either commit leaves the corresponding store unchanged;
    /// cancellation during or after either commit makes that store's result
    /// uncertain. Recover with [`MasterService::assistant_response`] and a
    /// re-list of the queue item before retrying. This method performs no
    /// blocking work and creates no detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid content, a stale fence,
    /// repository failure, deadline expiry, or cancellation.
    pub async fn complete_message(
        &self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
        session_id: SessionId,
        request_id: RequestId,
        occurred_at: Timestamp,
        content: impl Into<String>,
    ) -> Result<QueueChange, Error> {
        let outcome = self
            .sessions
            .append_assistant_response(session_id, request_id, occurred_at, content)
            .await?;
        self.queue
            .complete_claim(
                item_id,
                fence,
                QueueCompletionOutcome::Succeeded {
                    terminal_event_sequence: outcome.event().sequence(),
                },
            )
            .await
            .map_err(repository_error)
    }

    /// Records a claimed checkpoint event and completes its queue item.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the session checkpoint command correlation"
    )]
    pub async fn complete_checkpoint(
        &self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
        label: impl Into<String>,
    ) -> Result<QueueChange, Error> {
        let outcome = self
            .sessions
            .create_checkpoint_command(session_id, request_id, command_identity, occurred_at, label)
            .await?;
        self.queue
            .complete_claim(
                item_id,
                fence,
                QueueCompletionOutcome::Succeeded {
                    terminal_event_sequence: outcome.event().sequence(),
                },
            )
            .await
            .map_err(repository_error)
    }

    /// Records a claimed model-profile selection and completes its queue item.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the session profile command correlation"
    )]
    pub async fn complete_model_profile(
        &self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
        profile: impl Into<String>,
    ) -> Result<QueueChange, Error> {
        let outcome = self
            .sessions
            .select_model_profile_command(
                session_id,
                request_id,
                command_identity,
                occurred_at,
                profile,
            )
            .await?;
        self.queue
            .complete_claim(
                item_id,
                fence,
                QueueCompletionOutcome::Succeeded {
                    terminal_event_sequence: outcome.event().sequence(),
                },
            )
            .await
            .map_err(repository_error)
    }

    /// Records claimed session completion and completes its queue item.
    pub async fn complete_session(
        &self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
    ) -> Result<QueueChange, Error> {
        let outcome = self
            .sessions
            .complete_session_command(session_id, request_id, command_identity, occurred_at)
            .await?;
        self.queue
            .complete_claim(
                item_id,
                fence,
                QueueCompletionOutcome::Succeeded {
                    terminal_event_sequence: outcome.event().sequence(),
                },
            )
            .await
            .map_err(repository_error)
    }

    /// Records a successful execution outcome: appends the durable execution
    /// result event, then completes the claim as
    /// [`QueueCompletionOutcome::Succeeded`] linking that event.
    ///
    /// Callers must hold the active claim's `fence` from [`Self::claim_next`]
    /// and must have already obtained `ExecutionAttemptReservation::New` from
    /// [`Self::reserve_execution_attempt`] for this request before launching
    /// the process this result describes. The recorded queue outcome is
    /// `Succeeded` regardless of the process's exit code: from the queue's
    /// perspective, the item completed observably once a terminal session
    /// event exists; the exit code is carried by `result` itself.
    ///
    /// # Errors
    ///
    /// Returns an invalid-request error for a correlation mismatch, the
    /// session repository's source-preserving error for the execution result
    /// append, or the queue repository's typed conflict for a stale or
    /// superseded fence and its source-preserving error otherwise.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before either commit leaves the corresponding store unchanged;
    /// cancellation during or after either commit makes that store's result
    /// uncertain. Recover with [`MasterService::execution_result`] and a
    /// re-list of the queue item before retrying. This method performs no
    /// blocking work and creates no detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for a correlation mismatch, a stale fence,
    /// repository failure, deadline expiry, or cancellation.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the session append correlation exactly"
    )]
    pub async fn complete_execution(
        &self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
        session_id: SessionId,
        request_id: RequestId,
        command_identity: CommandIdentity,
        occurred_at: Timestamp,
        result: ExecutionResult,
    ) -> Result<QueueChange, Error> {
        let outcome = self
            .sessions
            .append_execution_result(
                session_id,
                request_id,
                command_identity,
                occurred_at,
                result,
            )
            .await?;
        self.queue
            .complete_claim(
                item_id,
                fence,
                QueueCompletionOutcome::Succeeded {
                    terminal_event_sequence: outcome.event().sequence(),
                },
            )
            .await
            .map_err(repository_error)
    }

    /// Completes a claim as [`QueueCompletionOutcome::Failed`] with no
    /// terminal event, for a worker error known to have produced no
    /// external effect (no message was appended, no process was launched).
    ///
    /// Do not call this when an effect cannot be ruled out; use
    /// [`Self::mark_claim_unknown`] instead. This distinction is the
    /// crash-recovery safety boundary described by
    /// [`session::QueueItemState::Unknown`].
    ///
    /// # Errors
    ///
    /// Returns the queue repository's typed conflict for a stale or
    /// superseded fence, a semantic error when the item is not currently
    /// running, and its source-preserving operational error otherwise.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or
    /// after commit makes the result uncertain, so callers re-list before
    /// retrying. This method performs no blocking work and creates no
    /// detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for a stale fence, repository failure,
    /// deadline expiry, or cancellation.
    pub async fn fail_claim(
        &self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
    ) -> Result<QueueChange, Error> {
        self.queue
            .complete_claim(
                item_id,
                fence,
                QueueCompletionOutcome::Failed {
                    terminal_event_sequence: None,
                },
            )
            .await
            .map_err(repository_error)
    }

    /// Completes a claim as [`QueueCompletionOutcome::Unknown`], because a
    /// worker error left the item's external effect unprovable absent. The
    /// item is never retried automatically.
    ///
    /// # Errors
    ///
    /// Returns the queue repository's typed conflict for a stale or
    /// superseded fence, a semantic error when the item is not currently
    /// running, and its source-preserving operational error otherwise.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or
    /// after commit makes the result uncertain, so callers re-list before
    /// retrying. This method performs no blocking work and creates no
    /// detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for a stale fence, repository failure,
    /// deadline expiry, or cancellation.
    pub async fn mark_claim_unknown(
        &self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
    ) -> Result<QueueChange, Error> {
        self.queue
            .complete_claim(item_id, fence, QueueCompletionOutcome::Unknown)
            .await
            .map_err(repository_error)
    }

    /// Recovers every claim whose lease has expired as of `now`, applying
    /// the crash-recovery policy per item kind: a message returns to
    /// queued for another attempt, an execution moves to
    /// [`session::QueueItemState::Unknown`] and is never retried
    /// automatically since a prior process launch may already have run.
    ///
    /// A thin pass-through to [`QueueRepository::recover_expired_claims`];
    /// see its documentation for batching and partial-progress semantics.
    ///
    /// # Errors
    ///
    /// Returns the repository's source-preserving error for an operational
    /// failure or invalid persisted row.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// leaves already-committed recoveries durable and abandons the rest;
    /// callers may call this method again to make further progress. This
    /// method performs no blocking work and creates no detached task.
    ///
    /// # Panics
    ///
    /// This method does not panic for no expired claims, repository
    /// failure, deadline expiry, or cancellation.
    pub async fn recover_expired_claims(&self, now: Timestamp) -> Result<Vec<QueueChange>, Error> {
        self.queue
            .recover_expired_claims(now)
            .await
            .map_err(repository_error)
    }

    /// Loads a bounded, ordered page of the queue change feed after `after`,
    /// for a client resuming after reconnect.
    ///
    /// A thin pass-through to [`QueueRepository::changes_after`]. When the
    /// result is [`QueueChangesResult::SnapshotRequired`], callers must fall
    /// back to [`Self::list`] rather than replay history.
    ///
    /// # Errors
    ///
    /// Returns a semantic error for an invalid page request, and the
    /// repository's source-preserving error for operational failures or
    /// invalid persisted rows.
    ///
    /// The caller owns the deadline. This read-only operation leaves the
    /// queue unchanged on cancellation, performs no blocking work, and
    /// retains no cleanup task after completion or cancellation.
    ///
    /// # Panics
    ///
    /// This method does not panic for an invalid page request, repository
    /// failure, deadline expiry, or cancellation.
    pub async fn resume(
        &self,
        after: QueueChangeSequence,
        page_items: usize,
    ) -> Result<QueueChangesResult, Error> {
        self.queue
            .changes_after(after, page_items)
            .await
            .map_err(repository_error)
    }
}

#[cfg(test)]
mod tests;
