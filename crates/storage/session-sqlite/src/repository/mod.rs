use crate::prelude::*;
#[rustfmt::skip]
use crate::migration::migrator;
use crate::rows::{
    SessionEventRow, SessionSummaryRow, event_log_error, project_id_from_bytes, row_to_event,
    row_to_session_summary, session_id_from_bytes, timestamp_from_columns,
};
use base::BoxFuture;
use event_log::{EventHash, EventLog, EventPayload, LogEvent};
use id_base::{CommandIdentity, RequestId, SessionId};
use session::{
    AppendResult, CreateResult, EventInput, ExecutionAttemptReservation, IdempotencyKey,
    MAX_SESSION_EVENT_PAGE_EVENTS, MAX_SESSION_LIST_PAGE_SESSIONS, Session, SessionEventPage,
    SessionListPage, SessionRepository,
};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::str::FromStr;
use std::time::Duration;

mod queue;

#[derive(Clone, Debug)]
pub struct SqliteSessionRepository {
    pool: SqlitePool,
}

impl SqliteSessionRepository {
    /// Opens a session database, configures its connections, and runs all
    /// embedded migrations.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ErrorKind::Database`] for invalid URLs, connection failures,
    /// migration failures, and other SQLite failures. Existing database rows
    /// that violate storage invariants are reported as
    /// [`crate::ErrorKind::Database`] or [`crate::ErrorKind::InvalidData`] as appropriate.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed input.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation is
    /// observed at connection and migration await points; a connection that
    /// has not been returned is dropped with the future. SQLx may have applied
    /// earlier migration steps before a later step fails, so callers must
    /// rerun migration or recreate the repository before retrying. The caller
    /// must provide an appropriate async runtime and deadline for this
    /// connection and migration work.
    pub async fn connect(database_url: &str) -> Result<Self, Error> {
        let options = SqliteConnectOptions::from_str(database_url)
            .map_err(database_error)?
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5))
            .pragma("recursive_triggers", "ON");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(database_error)?;
        let repository = Self { pool };
        repository.migrate().await?;
        Ok(repository)
    }

    /// Applies all embedded migrations again, which is safe and idempotent.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ErrorKind::Database`] if the connection or migration cannot
    /// be configured or applied. A failed migration is rolled back by SQLx.
    ///
    /// The caller owns the deadline. Cancellation is observed while acquiring
    /// the connection and running migrations; the connection guard is dropped
    /// on cancellation. Migration steps already committed remain recorded by
    /// SQLx, so rerunning this method is the cleanup/recovery path. The method
    /// may wait for SQLite's configured busy timeout, but does not spawn
    /// detached tasks.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed configuration, SQLite
    /// failures, deadline expiry, or cancellation.
    pub async fn migrate(&self) -> Result<(), Error> {
        let mut connection = self.pool.acquire().await.map_err(database_error)?;
        configure_connection(&mut connection).await?;
        drop(connection);
        migrator().run(&self.pool).await.map_err(database_error)
    }

    #[cfg(test)]
    pub(crate) fn pool_for_test(&self) -> &SqlitePool {
        &self.pool
    }

    #[cfg(test)]
    pub(crate) async fn from_test_pool(pool: SqlitePool) -> Result<Self, Error> {
        let repository = Self { pool };
        repository.migrate().await?;
        Ok(repository)
    }

    /// Atomically creates a session and all of its events.
    ///
    /// A failure rolls back the complete write. Returns `Conflict` only for a
    /// known uniqueness violation; other SQLite failures are `Database`.
    ///
    /// # Errors
    ///
    /// Returns `Conflict` for a known uniqueness conflict, `InvalidData` for
    /// an invalid session/event invariant, or `Database` for another SQLite
    /// failure.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before transaction commit rolls back the complete create; cancellation
    /// while commit is in progress makes the durable result uncertain. Reload
    /// or inspect the database before retrying an uncertain call. The method
    /// performs synchronous SQLite work through async SQLx operations and
    /// retains no task after its future is dropped.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid session data, uniqueness
    /// conflicts, SQLite failures, deadline expiry, or cancellation.
    pub async fn create_session(&self, session: Session) -> Result<(), Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        EventLog::from_events(session.id(), session.events().to_vec()).map_err(event_log_error)?;
        let session_id = session.id().as_bytes().to_vec();
        let project_id = session.project_id().as_bytes().to_vec();
        let created_at = session.created_at();
        let created_seconds = created_at.unix_timestamp();
        let created_nanos = i64::from(created_at.nanosecond());
        let status = session.status().as_str().to_owned();
        sqlx::query!(
            "INSERT INTO session_metadata
             (session_id, project_id, created_seconds, created_nanos, status)
             VALUES (?, ?, ?, ?, ?)",
            session_id,
            project_id,
            created_seconds,
            created_nanos,
            status,
        )
        .execute(&mut *transaction)
        .await
        .map_err(|error| {
            classified_database_error(error, "session already exists or could not be created")
        })?;

        for event in session.events() {
            insert_event(&mut transaction, &session_id, event).await?;
        }
        transaction.commit().await.map_err(database_error)
    }

    /// Loads a committed session creation by request identifier.
    ///
    /// # Errors
    ///
    /// Returns `Conflict` for mismatched identity, `InvalidData` for a corrupt
    /// mapping, or `Database` with its SQLite source for operational failure.
    ///
    /// The caller owns the deadline. Cancellation is read-only and releases the
    /// transaction guard. Events are returned in order; async SQLx owns the
    /// SQLite work and no task or cleanup obligation is detached.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed rows, conflicts, SQLite errors,
    /// deadline expiry, or cancellation.
    pub async fn load_created_session(
        &self,
        key: IdempotencyKey,
    ) -> Result<Option<CreateResult>, Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let result = load_created_from(&mut transaction, key).await?;
        transaction.rollback().await.map_err(database_error)?;
        Ok(result)
    }

    /// Atomically creates a session and its durable idempotency record.
    ///
    /// # Errors
    ///
    /// Returns `Conflict` for an existing incompatible session/request,
    /// `InvalidData` for invalid session state, or source-preserving `Database`
    /// for another SQLite failure.
    ///
    /// The caller owns the deadline. The session metadata, ordered events, and
    /// replay mapping commit in one transaction. Cancellation before commit rolls
    /// back; cancellation racing with commit is recovered by loading the key.
    /// SQLx performs the SQLite work without a detached task, and dropping the
    /// future releases its transaction/connection resources.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid session data, conflicts, SQLite
    /// failure, deadline expiry, or cancellation.
    pub async fn create_session_idempotent(
        &self,
        session: Session,
        key: IdempotencyKey,
    ) -> Result<CreateResult, Error> {
        let mut transaction = begin_immediate_write(&self.pool).await?;
        if let Some(result) = load_created_from(&mut transaction, key).await? {
            transaction.rollback().await.map_err(database_error)?;
            return Ok(result);
        }

        EventLog::from_events(session.id(), session.events().to_vec()).map_err(event_log_error)?;
        let session_id = session.id().as_bytes().to_vec();
        let project_id = session.project_id().as_bytes().to_vec();
        let created_at = session.created_at();
        let created_seconds = created_at.unix_timestamp();
        let created_nanos = i64::from(created_at.nanosecond());
        let status = session.status().as_str().to_owned();
        sqlx::query!(
            "INSERT INTO session_metadata
             (session_id, project_id, created_seconds, created_nanos, status)
             VALUES (?, ?, ?, ?, ?)",
            session_id,
            project_id,
            created_seconds,
            created_nanos,
            status,
        )
        .execute(&mut *transaction)
        .await
        .map_err(|error| {
            classified_database_error(error, "session already exists or could not be created")
        })?;
        for event in session.events() {
            insert_event(&mut transaction, &session_id, event).await?;
        }
        let request_id = key.request_id().as_bytes().to_vec();
        let command_identity = key.command_identity().as_bytes().to_vec();
        sqlx::query!(
            "INSERT INTO session_creation_idempotency
             (request_id, command_identity, session_id)
             VALUES (?, ?, ?)",
            request_id,
            command_identity,
            session_id,
        )
        .execute(&mut *transaction)
        .await
        .map_err(|error| {
            classified_database_error(error, "could not persist session creation idempotency")
        })?;
        transaction.commit().await.map_err(database_error)?;
        Ok(CreateResult::new(session, false))
    }

    /// Loads and validates a session projection without changing the database.
    ///
    /// Corrupt rows return `InvalidData`; a session identifier belonging to a
    /// different database returns `Conflict`.
    ///
    /// # Errors
    ///
    /// Returns `InvalidData`, `Conflict`, or `Database` as described above.
    ///
    /// The caller owns the deadline. This read-only operation observes
    /// cancellation at database await points and leaves no durable change or
    /// detached cleanup work. The connection/transaction guard is released
    /// when the future is cancelled.
    ///
    /// # Panics
    ///
    /// This method does not panic for a missing or mismatched session,
    /// malformed persisted data, SQLite failure, deadline expiry, or
    /// cancellation.
    pub async fn load_session(&self, session_id: SessionId) -> Result<Option<Session>, Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let session = load_session_from(&mut transaction, session_id).await?;
        transaction.rollback().await.map_err(database_error)?;
        Ok(session)
    }

    /// Loads one bounded, ordered page of events without reconstructing the
    /// complete session projection.
    ///
    /// # Errors
    ///
    /// Returns `InvalidData` for malformed persisted rows or inconsistent page
    /// metadata, `Conflict` for a different session or an ahead cursor, and
    /// `Database` for SQLite failures. A zero or oversized page request is
    /// rejected before any database work begins.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation is
    /// observed at SQLite await points; this operation is read-only and never
    /// partially commits session state. Successful events are ordered by
    /// ascending sequence and bounded by `page_events`. Database work is
    /// asynchronous and does not block an executor thread. The read
    /// transaction is rolled back on normal completion and is released by
    /// its guard if the future is cancelled or returns an error; no task is
    /// detached and no cleanup obligation escapes this method.
    ///
    /// # Panics
    ///
    /// This method does not panic for an invalid page request, malformed
    /// persisted row, cursor conflict, SQLite failure, deadline expiry, or
    /// cancellation.
    pub async fn load_event_page(
        &self,
        session_id: SessionId,
        next_sequence: u64,
        page_events: usize,
    ) -> Result<Option<SessionEventPage>, Error> {
        if next_sequence == 0 {
            return Err(session_sqlite_err!(
                Conflict,
                "next event sequence must be positive",
            ));
        }
        if page_events == 0 || page_events > MAX_SESSION_EVENT_PAGE_EVENTS {
            return Err(session_sqlite_err!(
                Conflict,
                "event page size exceeds its configured limit",
            ));
        }
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let session_id_bytes = session_id.as_bytes().to_vec();
        let Some(metadata) = sqlx::query!(
            "SELECT session_id FROM session_metadata WHERE session_id = ?",
            session_id_bytes,
        )
        .fetch_optional(&mut *transaction)
        .await
        .map_err(database_error)?
        else {
            transaction.rollback().await.map_err(database_error)?;
            return Ok(None);
        };
        if session_id_from_bytes(&metadata.session_id)? != session_id {
            return Err(session_sqlite_err!(
                Conflict,
                "requested session does not belong to this database",
            ));
        }

        let persisted_last_sequence = sqlx::query_scalar!(
            "SELECT COALESCE(MAX(sequence), 0) AS \"last_sequence!: i64\"
             FROM session_events WHERE session_ref = ?",
            session_id_bytes,
        )
        .fetch_one(&mut *transaction)
        .await
        .map_err(database_error)?;
        let persisted_last_sequence = u64::try_from(persisted_last_sequence).map_err(|error| {
            session_sqlite_err!(
                InvalidData,
                "persisted event sequence is outside the supported range",
                error,
            )
        })?;
        if persisted_last_sequence == 0 {
            return Err(session_sqlite_err!(
                InvalidData,
                "session metadata exists without its initial event",
            ));
        }
        let persisted_end = persisted_last_sequence.checked_add(1).ok_or_else(|| {
            session_sqlite_err!(InvalidData, "persisted event sequence overflowed")
        })?;
        if next_sequence > persisted_end {
            return Err(session_sqlite_err!(
                Conflict,
                "event page cursor is ahead of persisted history",
            ));
        }

        let cursor_hash = if next_sequence == 1 {
            None
        } else {
            let sequence = i64::try_from(next_sequence - 1).map_err(|error| {
                session_sqlite_err!(InvalidData, "event sequence exceeds SQLite range", error,)
            })?;
            let hash = sqlx::query_scalar!(
                "SELECT event_hash as \"event_hash!: Vec<u8>\"
                 FROM session_events WHERE session_ref = ? AND sequence = ?",
                session_id_bytes,
                sequence,
            )
            .fetch_optional(&mut *transaction)
            .await
            .map_err(database_error)?;
            hash.map(|bytes| EventHash::from_bytes(&bytes))
                .transpose()
                .map_err(event_log_error)?
        };

        let first_sequence = i64::try_from(next_sequence).map_err(|error| {
            session_sqlite_err!(InvalidData, "event sequence exceeds SQLite range", error,)
        })?;
        let query_limit = i64::try_from(page_events + 1).map_err(|error| {
            session_sqlite_err!(InvalidData, "event page limit exceeds SQLite range", error,)
        })?;
        let rows = sqlx::query_as!(
            SessionEventRow,
            "SELECT sequence, event_id, occurred_seconds, occurred_nanos,
                    previous_hash, event_hash, kind, body
             FROM session_events
             WHERE session_ref = ? AND sequence >= ?
             ORDER BY sequence ASC
             LIMIT ?",
            session_id_bytes,
            first_sequence,
            query_limit,
        )
        .fetch_all(&mut *transaction)
        .await
        .map_err(database_error)?;
        let has_more = rows.len() > page_events;
        let mut rows = rows;
        if has_more {
            rows.truncate(page_events);
        }
        let mut events = Vec::with_capacity(rows.len());
        for row in rows {
            events.push(row_to_event(session_id, row)?);
        }
        let page = SessionEventPage::new(events, persisted_last_sequence, cursor_hash, has_more)
            .map_err(session_error)?;
        transaction.rollback().await.map_err(database_error)?;
        Ok(Some(page))
    }

    /// Lists sessions ordered by ascending creation time, bounded and
    /// cursor-paginated. Does not touch `session_events`.
    ///
    /// # Errors
    ///
    /// Returns `Conflict` for a zero or oversized page request or a cursor
    /// that does not identify an existing session, `InvalidData` for a
    /// malformed persisted row, and `Database` for another SQLite failure.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation is
    /// observed at SQLite await points; this operation is read-only and never
    /// partially commits session state. A successful page is ordered by
    /// ascending creation time and bounded by `page_sessions`. Database work
    /// is asynchronous and does not block an executor thread. The read
    /// transaction is rolled back on normal completion and is released by its
    /// guard if the future is cancelled or returns an error; no task is
    /// detached and no cleanup obligation escapes this method.
    ///
    /// # Panics
    ///
    /// This method does not panic for an invalid page request, an unknown
    /// cursor, a malformed persisted row, SQLite failure, deadline expiry, or
    /// cancellation.
    pub async fn list_session_summaries(
        &self,
        after: Option<SessionId>,
        page_sessions: usize,
    ) -> Result<SessionListPage, Error> {
        if page_sessions == 0 || page_sessions > MAX_SESSION_LIST_PAGE_SESSIONS {
            return Err(session_sqlite_err!(
                Conflict,
                "session list page size exceeds its configured limit",
            ));
        }
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let query_limit = i64::try_from(page_sessions + 1).map_err(|error| {
            session_sqlite_err!(
                InvalidData,
                "session list page limit exceeds SQLite range",
                error,
            )
        })?;

        let rows = if let Some(after) = after {
            let after_bytes = after.as_bytes().to_vec();
            let cursor = sqlx::query!(
                "SELECT created_seconds, created_nanos
                 FROM session_metadata WHERE session_id = ?",
                after_bytes,
            )
            .fetch_optional(&mut *transaction)
            .await
            .map_err(database_error)?
            .ok_or_else(|| session_sqlite_err!(Conflict, "session list cursor does not exist"))?;
            sqlx::query_as!(
                SessionSummaryRow,
                "SELECT session_id, project_id, created_seconds, created_nanos, status
                 FROM session_metadata
                 WHERE (created_seconds, created_nanos, session_id) > (?, ?, ?)
                 ORDER BY created_seconds, created_nanos, session_id
                 LIMIT ?",
                cursor.created_seconds,
                cursor.created_nanos,
                after_bytes,
                query_limit,
            )
            .fetch_all(&mut *transaction)
            .await
            .map_err(database_error)?
        } else {
            sqlx::query_as!(
                SessionSummaryRow,
                "SELECT session_id, project_id, created_seconds, created_nanos, status
                 FROM session_metadata
                 ORDER BY created_seconds, created_nanos, session_id
                 LIMIT ?",
                query_limit,
            )
            .fetch_all(&mut *transaction)
            .await
            .map_err(database_error)?
        };
        let has_more = rows.len() > page_sessions;
        let mut rows = rows;
        if has_more {
            rows.truncate(page_sessions);
        }
        let mut sessions = Vec::with_capacity(rows.len());
        for row in rows {
            sessions.push(row_to_session_summary(row)?);
        }
        let page = SessionListPage::new(sessions, has_more).map_err(session_error)?;
        transaction.rollback().await.map_err(database_error)?;
        Ok(page)
    }

    /// Appends one event and updates the projection in one transaction.
    ///
    /// A failed append leaves the prior committed prefix intact.
    ///
    /// # Errors
    ///
    /// Returns `NotFound` when the session does not exist, a semantic session
    /// error for an invalid transition, or `Database` for SQLite failure.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit rolls back the event and projection together; cancellation
    /// during commit leaves the result uncertain, so callers must reload before
    /// retrying. Events remain ordered by the session sequence, and no task
    /// outlives this future.
    ///
    /// # Panics
    ///
    /// This method does not panic for a missing session, invalid lifecycle
    /// transition, SQLite failure, deadline expiry, or cancellation.
    pub async fn append_event(
        &self,
        session_id: SessionId,
        input: EventInput,
    ) -> Result<Session, Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let mut session = load_session_from(&mut transaction, session_id)
            .await?
            .ok_or_else(|| session_sqlite_err!(NotFound, "session does not exist"))?;
        let event = session.append(input).map_err(session_error)?;
        let session_id_bytes = session_id.as_bytes().to_vec();
        insert_event(&mut transaction, &session_id_bytes, &event).await?;
        let status = session.status().as_str().to_owned();
        sqlx::query!(
            "UPDATE session_metadata SET status = ? WHERE session_id = ?",
            status,
            session_id_bytes,
        )
        .execute(&mut *transaction)
        .await
        .map_err(database_error)?;
        transaction.commit().await.map_err(database_error)?;
        Ok(session)
    }

    /// Appends one event with durable request-id replay semantics.
    ///
    /// A retry with the same command identity returns the committed event;
    /// reuse with a different identity returns `Conflict`. Cancellation or a
    /// database error may leave no new event, and callers should reload before
    /// retrying an uncertain operation.
    ///
    /// # Errors
    ///
    /// Returns `NotFound`, `Conflict`, `InvalidData`, or `Database` for the
    /// corresponding session, idempotency, validation, or SQLite failure.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation before
    /// commit rolls back the event and idempotency record together; cancellation
    /// during commit can make the replay result uncertain. Reload before
    /// retrying. The transaction owns all cleanup and no detached task remains
    /// after this future is dropped.
    ///
    /// # Panics
    ///
    /// This method does not panic for an invalid request identity, missing
    /// session, inconsistent idempotency record, SQLite failure, deadline
    /// expiry, or cancellation.
    pub async fn append_idempotent_event(
        &self,
        session_id: SessionId,
        key: IdempotencyKey,
        input: EventInput,
    ) -> Result<AppendResult, Error> {
        let mut transaction = begin_immediate_write(&self.pool).await?;
        let mut session = load_session_from(&mut transaction, session_id)
            .await?
            .ok_or_else(|| session_sqlite_err!(NotFound, "session does not exist"))?;

        // Creation and in-session commands share the request-ID namespace.
        // A mismatched identity is reported by the creation lookup before an
        // append record can be created for the same request.
        if load_created_from(&mut transaction, key).await?.is_some() {
            return Err(session_sqlite_err!(
                Conflict,
                "session creation request ID cannot be reused for another command",
            ));
        }
        if let EventPayload::ExecutionResult(result) = input.payload()
            && (result.request_id() != key.request_id()
                || result.command_identity() != key.command_identity())
        {
            return Err(session_sqlite_err!(
                Conflict,
                "execution result correlation does not match its reservation",
            ));
        }

        if let Some(record) =
            load_idempotency(&mut transaction, session_id, key.request_id()).await?
        {
            if record.command_identity != key.command_identity() {
                return Err(session_sqlite_err!(
                    Conflict,
                    "request ID was already used for a different command",
                ));
            }
            let event =
                session
                    .events()
                    .iter()
                    .find(|event| event.sequence() == record.event_sequence)
                    .cloned()
                    .ok_or_else(|| {
                        session_sqlite_err!(
                            InvalidData,
                            "idempotency record refers to a missing event",
                        )
                    })?;
            transaction.rollback().await.map_err(database_error)?;
            return Ok(AppendResult::new(session, event, true));
        }
        match (
            load_execution_attempt(&mut transaction, session_id, key.request_id()).await?,
            input.payload(),
        ) {
            (Some(identity), EventPayload::ExecutionResult(_))
                if identity == key.command_identity() => {}
            (Some(_), EventPayload::ExecutionResult(_)) => {
                return Err(session_sqlite_err!(
                    Conflict,
                    "execution request ID was already used for a different command",
                ));
            }
            (Some(_), _) => {
                return Err(session_sqlite_err!(
                    Conflict,
                    "execution attempt can only commit an execution result",
                ));
            }
            (None, EventPayload::ExecutionResult(_)) => {
                return Err(session_sqlite_err!(
                    Conflict,
                    "execution result requires a prior execution attempt reservation",
                ));
            }
            (None, _) => {}
        }

        let event = session.append(input).map_err(session_error)?;
        let session_id_bytes = session_id.as_bytes().to_vec();
        insert_event(&mut transaction, &session_id_bytes, &event).await?;
        let status = session.status().as_str().to_owned();
        sqlx::query!(
            "UPDATE session_metadata SET status = ? WHERE session_id = ?",
            status,
            session_id_bytes,
        )
        .execute(&mut *transaction)
        .await
        .map_err(database_error)?;
        insert_idempotency(&mut transaction, session_id, key, event.sequence()).await?;
        transaction.commit().await.map_err(database_error)?;
        Ok(AppendResult::new(session, event, false))
    }

    /// Atomically reserves a side-effecting execution attempt before launch.
    ///
    /// A matching reservation is returned as `Existing`, which callers must
    /// treat as an uncertain prior effect. A matching committed execution
    /// result also returns `Existing` so callers can recheck and replay it; a
    /// different identity or another command is a conflict.
    ///
    /// # Errors
    ///
    /// Returns `NotFound`, `Conflict`, `InvalidData`, or `Database` for the
    /// corresponding session, identity, storage, or SQLite failure. A
    /// commit-racing cancellation/error is recovered by retrying the same key.
    ///
    /// The caller owns deadline and cancellation policy. The immediate write
    /// transaction serializes independent repository instances before reading
    /// or inserting the reservation. Dropping this future rolls back any
    /// uncommitted reservation and releases its transaction without detached
    /// cleanup.
    ///
    /// # Panics
    ///
    /// This method does not panic for missing sessions, identity conflicts,
    /// SQLite failures, deadline expiry, or cancellation.
    pub async fn reserve_execution_attempt(
        &self,
        session_id: SessionId,
        key: IdempotencyKey,
    ) -> Result<ExecutionAttemptReservation, Error> {
        let mut transaction = begin_immediate_write(&self.pool).await?;
        let session = load_session_from(&mut transaction, session_id)
            .await?
            .ok_or_else(|| session_sqlite_err!(NotFound, "session does not exist"))?;
        if load_created_from(&mut transaction, key).await?.is_some() {
            return Err(session_sqlite_err!(
                Conflict,
                "session creation request ID cannot be reused for execution",
            ));
        }
        if let Some(record) =
            load_idempotency(&mut transaction, session_id, key.request_id()).await?
        {
            if record.command_identity != key.command_identity() {
                return Err(session_sqlite_err!(
                    Conflict,
                    "request ID was already used for a different command",
                ));
            }
            let event =
                session
                    .events()
                    .iter()
                    .find(|event| event.sequence() == record.event_sequence)
                    .ok_or_else(|| {
                        session_sqlite_err!(
                            InvalidData,
                            "idempotency record refers to a missing event",
                        )
                    })?;
            if !matches!(event.payload(), EventPayload::ExecutionResult(_)) {
                return Err(session_sqlite_err!(
                    Conflict,
                    "execution request already has a committed command",
                ));
            }
            transaction.rollback().await.map_err(database_error)?;
            return Ok(ExecutionAttemptReservation::Existing);
        }
        if let Some(identity) =
            load_execution_attempt(&mut transaction, session_id, key.request_id()).await?
        {
            if identity != key.command_identity() {
                return Err(session_sqlite_err!(
                    Conflict,
                    "execution request ID was already used for a different command",
                ));
            }
            transaction.rollback().await.map_err(database_error)?;
            return Ok(ExecutionAttemptReservation::Existing);
        }
        let session_id_bytes = session_id.as_bytes().to_vec();
        let request_id_bytes = key.request_id().as_bytes().to_vec();
        let command_identity = key.command_identity().as_bytes().to_vec();
        sqlx::query!(
            "INSERT INTO session_execution_attempts (session_id, request_id, command_identity)
             VALUES (?, ?, ?)",
            session_id_bytes,
            request_id_bytes,
            command_identity,
        )
        .execute(&mut *transaction)
        .await
        .map_err(database_error)?;
        transaction.commit().await.map_err(database_error)?;
        Ok(ExecutionAttemptReservation::New)
    }

    /// Reads a session-scoped durable command identity without mutation.
    ///
    /// # Errors
    /// Returns a source-preserving database or malformed-record error. Absence
    /// is returned as `None`.
    ///
    /// The caller owns the deadline. The read transaction is rolled back
    /// before success, preserves event order and all stored state, and releases
    /// its connection on error or cancellation. SQLx performs asynchronous I/O;
    /// this method spawns no blocking or detached cleanup work. Cancellation
    /// cannot partially commit because the operation is read-only.
    ///
    /// # Panics
    /// This method does not panic for absent requests, corrupt identities,
    /// database failure, deadline expiry, or cancellation.
    pub async fn load_command_identity_record(
        &self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> Result<Option<CommandIdentity>, Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let record = load_idempotency(&mut transaction, session_id, request_id).await?;
        transaction.rollback().await.map_err(database_error)?;
        Ok(record.map(|record| record.command_identity))
    }

    /// Loads the durable assistant response for an existing message request.
    ///
    /// # Errors
    ///
    /// Returns `NotFound` when the session or originating request is absent,
    /// `Conflict` when the request does not identify a message, `InvalidData`
    /// for malformed or duplicate persisted correlation, and `Database` for a
    /// source-preserving SQLite failure. An error never means the response is
    /// safely absent.
    ///
    /// The caller owns the deadline. This read-only transaction preserves event
    /// order and leaves storage unchanged on error or cancellation. SQLx I/O is
    /// asynchronous and does not block an executor thread. The transaction and
    /// connection guards are released when this future completes or is dropped;
    /// no task or cleanup work is detached.
    ///
    /// # Panics
    ///
    /// This method does not panic for missing or malformed state, duplicate
    /// correlation, SQLite failure, deadline expiry, or cancellation.
    pub async fn load_assistant_response_event(
        &self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> Result<Option<LogEvent>, Error> {
        let mut transaction = self.pool.begin().await.map_err(database_error)?;
        let session = load_session_from(&mut transaction, session_id)
            .await?
            .ok_or_else(|| session_sqlite_err!(NotFound, "session does not exist"))?;
        validate_message_request(&mut transaction, &session, session_id, request_id).await?;
        let response = find_assistant_response(&session, request_id)?;
        transaction.rollback().await.map_err(database_error)?;
        Ok(response)
    }

    /// Atomically appends or replays a response correlated to a message request.
    ///
    /// # Errors
    ///
    /// Returns `NotFound` for an absent session or originating request,
    /// `Conflict` for mismatched/non-message correlation, `InvalidData` for an
    /// invalid payload or malformed persisted state, and `Database` for a
    /// source-preserving SQLite failure. A commit-racing error leaves the
    /// durable outcome uncertain.
    ///
    /// The originating message precedes the assistant event in session order.
    /// Concurrent callers serialize through SQLite's immediate write boundary
    /// and replay the first committed response, including callers using separate
    /// repository instances for the same database. The caller owns the deadline.
    /// Cancellation before transaction commit rolls back the append;
    /// cancellation during commit requires recovery through
    /// [`Self::load_assistant_response_event`]. SQLx operations do not block an
    /// executor thread, and dropping this future releases its transaction and
    /// connection without detached cleanup.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid input, missing or malformed state,
    /// conflict, SQLite failure, deadline expiry, or cancellation.
    pub async fn append_assistant_response_event(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        input: EventInput,
    ) -> Result<AppendResult, Error> {
        match input.payload() {
            EventPayload::AssistantResponse(response) if response.request_id() == request_id => {}
            EventPayload::AssistantResponse(_) => {
                return Err(session_sqlite_err!(
                    Conflict,
                    "assistant response request correlation does not match",
                ));
            }
            _ => {
                return Err(session_sqlite_err!(
                    InvalidData,
                    "assistant response append requires an assistant response event",
                ));
            }
        }

        let mut transaction = begin_immediate_write(&self.pool).await?;
        let mut session = load_session_from(&mut transaction, session_id)
            .await?
            .ok_or_else(|| session_sqlite_err!(NotFound, "session does not exist"))?;
        validate_message_request(&mut transaction, &session, session_id, request_id).await?;
        if let Some(event) = find_assistant_response(&session, request_id)? {
            transaction.rollback().await.map_err(database_error)?;
            return Ok(AppendResult::new(session, event, true));
        }

        let event = session.append(input).map_err(session_error)?;
        let session_id_bytes = session_id.as_bytes().to_vec();
        insert_event(&mut transaction, &session_id_bytes, &event).await?;
        transaction.commit().await.map_err(database_error)?;
        Ok(AppendResult::new(session, event, false))
    }
}

fn find_assistant_response(
    session: &Session,
    request_id: RequestId,
) -> Result<Option<LogEvent>, Error> {
    let mut responses = session.events().iter().filter(|event| {
        matches!(
            event.payload(),
            EventPayload::AssistantResponse(response) if response.request_id() == request_id
        )
    });
    let response = responses.next().cloned();
    if responses.next().is_some() {
        return Err(session_sqlite_err!(
            InvalidData,
            "message request has multiple assistant responses",
        ));
    }
    Ok(response)
}

async fn validate_message_request(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session: &Session,
    session_id: SessionId,
    request_id: RequestId,
) -> Result<(), Error> {
    let record = load_idempotency(transaction, session_id, request_id)
        .await?
        .ok_or_else(|| session_sqlite_err!(NotFound, "message request does not exist"))?;
    let event = session
        .events()
        .iter()
        .find(|event| event.sequence() == record.event_sequence)
        .ok_or_else(|| {
            session_sqlite_err!(InvalidData, "message request refers to a missing event")
        })?;
    if !matches!(event.payload(), EventPayload::Message { .. }) {
        return Err(session_sqlite_err!(
            Conflict,
            "assistant response request does not identify a message",
        ));
    }
    Ok(())
}

/// Starts a write transaction that obtains SQLite's database-wide writer lock
/// before any idempotency or session state is read. This lets independently
/// pooled repositories recheck the winner's committed record instead of both
/// observing an absent record and racing their writes.
async fn begin_immediate_write(
    pool: &SqlitePool,
) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>, Error> {
    pool.begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(database_error)
}

async fn configure_connection(
    connection: &mut sqlx::pool::PoolConnection<sqlx::Sqlite>,
) -> Result<(), Error> {
    sqlx::query!("PRAGMA foreign_keys = ON")
        .execute(&mut **connection)
        .await
        .map_err(database_error)?;
    sqlx::query!("PRAGMA recursive_triggers = ON")
        .execute(&mut **connection)
        .await
        .map_err(database_error)?;
    Ok(())
}

impl SessionRepository for SqliteSessionRepository {
    type Error = Error;

    fn create<'a>(&'a self, session: Session) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(self.create_session(session))
    }

    fn load_created<'a>(
        &'a self,
        key: IdempotencyKey,
    ) -> BoxFuture<'a, Result<Option<CreateResult>, Self::Error>> {
        Box::pin(self.load_created_session(key))
    }

    fn create_idempotent<'a>(
        &'a self,
        session: Session,
        key: IdempotencyKey,
    ) -> BoxFuture<'a, Result<CreateResult, Self::Error>> {
        Box::pin(self.create_session_idempotent(session, key))
    }

    fn load<'a>(
        &'a self,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<Option<Session>, Self::Error>> {
        Box::pin(self.load_session(session_id))
    }

    fn load_page<'a>(
        &'a self,
        session_id: SessionId,
        next_sequence: u64,
        page_events: usize,
    ) -> BoxFuture<'a, Result<Option<SessionEventPage>, Self::Error>> {
        Box::pin(self.load_event_page(session_id, next_sequence, page_events))
    }

    fn list_sessions<'a>(
        &'a self,
        after: Option<SessionId>,
        page_sessions: usize,
    ) -> BoxFuture<'a, Result<SessionListPage, Self::Error>> {
        Box::pin(self.list_session_summaries(after, page_sessions))
    }

    fn append<'a>(
        &'a self,
        session_id: SessionId,
        input: EventInput,
    ) -> BoxFuture<'a, Result<Session, Self::Error>> {
        Box::pin(self.append_event(session_id, input))
    }

    fn append_idempotent<'a>(
        &'a self,
        session_id: SessionId,
        key: IdempotencyKey,
        input: EventInput,
    ) -> BoxFuture<'a, Result<AppendResult, Self::Error>> {
        Box::pin(self.append_idempotent_event(session_id, key, input))
    }

    fn reserve_execution_attempt<'a>(
        &'a self,
        session_id: SessionId,
        key: IdempotencyKey,
    ) -> BoxFuture<'a, Result<ExecutionAttemptReservation, Self::Error>> {
        Box::pin(self.reserve_execution_attempt(session_id, key))
    }

    fn load_command_identity<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> BoxFuture<'a, Result<Option<CommandIdentity>, Self::Error>> {
        Box::pin(self.load_command_identity_record(session_id, request_id))
    }

    fn load_assistant_response<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> BoxFuture<'a, Result<Option<LogEvent>, Self::Error>> {
        Box::pin(self.load_assistant_response_event(session_id, request_id))
    }

    fn append_assistant_response<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
        input: EventInput,
    ) -> BoxFuture<'a, Result<AppendResult, Self::Error>> {
        Box::pin(self.append_assistant_response_event(session_id, request_id, input))
    }
}

pub(crate) fn database_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    session_sqlite_err!(Database, "SQLite operation failed", error,)
}

pub(crate) fn classified_database_error(error: sqlx::Error, message: &'static str) -> Error {
    if let Some(database_error) = error.as_database_error() {
        if database_error.is_unique_violation() {
            return session_sqlite_err!(Conflict, message, error,);
        }
        if database_error.is_check_violation() || database_error.is_foreign_key_violation() {
            return session_sqlite_err!(InvalidData, message, error,);
        }
    }
    database_error(error)
}

pub(crate) fn session_error(error: session::Error) -> Error {
    session_sqlite_err!(InvalidData, "session event data is invalid", error,)
}

async fn load_session_from(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: SessionId,
) -> Result<Option<Session>, Error> {
    let session_id_bytes = session_id.as_bytes().to_vec();
    let Some(row) = sqlx::query!(
        "SELECT session_id, project_id, created_seconds, created_nanos, status
         FROM session_metadata WHERE session_id = ?",
        session_id_bytes,
    )
    .fetch_optional(&mut **transaction)
    .await
    .map_err(database_error)?
    else {
        return Ok(None);
    };

    let stored_session_id = session_id_from_bytes(&row.session_id)?;
    if stored_session_id != session_id {
        return Err(session_sqlite_err!(
            Conflict,
            "requested session does not belong to this database",
        ));
    }
    let project_id = project_id_from_bytes(&row.project_id)?;
    let created_at = timestamp_from_columns(row.created_seconds, row.created_nanos)?;
    let stored_status = row.status;

    let rows = sqlx::query_as!(
        SessionEventRow,
        "SELECT sequence, event_id, occurred_seconds, occurred_nanos,
                previous_hash, event_hash, kind, body
         FROM session_events WHERE session_ref = ? ORDER BY sequence ASC",
        session_id_bytes,
    )
    .fetch_all(&mut **transaction)
    .await
    .map_err(database_error)?;

    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        events.push(row_to_event(session_id, row)?);
    }

    let session =
        Session::from_events(session_id, project_id, created_at, events).map_err(session_error)?;
    if session.status().as_str() != stored_status {
        return Err(session_sqlite_err!(
            InvalidData,
            "session projection status does not match its event log",
        ));
    }
    Ok(Some(session))
}

async fn load_created_from(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: IdempotencyKey,
) -> Result<Option<CreateResult>, Error> {
    let request_id = key.request_id().as_bytes().to_vec();
    let Some(row) = sqlx::query!(
        "SELECT command_identity, session_id
         FROM session_creation_idempotency WHERE request_id = ?",
        request_id,
    )
    .fetch_optional(&mut **transaction)
    .await
    .map_err(database_error)?
    else {
        return Ok(None);
    };
    let identity: [u8; 32] = row.command_identity.try_into().map_err(|_bytes| {
        session_sqlite_err!(
            InvalidData,
            "creation command identity must contain 32 bytes"
        )
    })?;
    if CommandIdentity::from_bytes(identity) != key.command_identity() {
        return Err(session_sqlite_err!(
            Conflict,
            "request ID was already used for a different session creation",
        ));
    }
    let session_id = session_id_from_bytes(&row.session_id)?;
    let session = load_session_from(transaction, session_id)
        .await?
        .ok_or_else(|| {
            session_sqlite_err!(
                InvalidData,
                "session creation idempotency refers to a missing session",
            )
        })?;
    Ok(Some(CreateResult::new(session, true)))
}

async fn insert_event(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_ref: &[u8],
    event: &LogEvent,
) -> Result<(), Error> {
    event.payload().validate().map_err(event_log_error)?;
    let sequence = i64::try_from(event.sequence()).map_err(|error| {
        session_sqlite_err!(
            InvalidData,
            "event sequence exceeds SQLite integer range",
            error,
        )
    })?;
    let event_id = event.event_id().as_bytes().to_vec();
    let occurred_seconds = event.occurred_at().unix_timestamp();
    let occurred_nanos = i64::from(event.occurred_at().nanosecond());
    let previous_hash = event.previous_hash().map(|hash| hash.as_bytes().to_vec());
    let event_hash = event.hash().as_bytes().to_vec();
    let kind = event.payload().kind().to_owned();
    let body = event.payload().body().to_owned();
    sqlx::query!(
        "INSERT INTO session_events
         (session_ref, sequence, event_id, occurred_seconds, occurred_nanos,
          previous_hash, event_hash, kind, body)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        session_ref,
        sequence,
        event_id,
        occurred_seconds,
        occurred_nanos,
        previous_hash,
        event_hash,
        kind,
        body,
    )
    .execute(&mut **transaction)
    .await
    .map_err(|error| {
        classified_database_error(error, "event already exists or could not be stored")
    })?;
    Ok(())
}

struct IdempotencyRecord {
    command_identity: CommandIdentity,
    event_sequence: u64,
}

async fn load_idempotency(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: SessionId,
    request_id: RequestId,
) -> Result<Option<IdempotencyRecord>, Error> {
    let session_id = session_id.as_bytes().to_vec();
    let request_id = request_id.as_bytes().to_vec();
    let Some(row) = sqlx::query!(
        "SELECT command_identity, outcome, event_sequence
         FROM session_idempotency WHERE session_id = ? AND request_id = ?",
        session_id,
        request_id,
    )
    .fetch_optional(&mut **transaction)
    .await
    .map_err(database_error)?
    else {
        return Ok(None);
    };
    let outcome = row.outcome;
    if outcome != "event" {
        return Err(session_sqlite_err!(
            InvalidData,
            "idempotency record has an unknown outcome",
        ));
    }
    let identity = row.command_identity;
    let command_identity: [u8; 32] = identity.try_into().map_err(|_bytes| {
        session_sqlite_err!(InvalidData, "command identity must contain 32 bytes")
    })?;
    let event_sequence = row.event_sequence.try_into().map_err(|error| {
        session_sqlite_err!(InvalidData, "idempotency event sequence is negative", error,)
    })?;
    Ok(Some(IdempotencyRecord {
        command_identity: CommandIdentity::from_bytes(command_identity),
        event_sequence,
    }))
}

async fn load_execution_attempt(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: SessionId,
    request_id: RequestId,
) -> Result<Option<CommandIdentity>, Error> {
    let session_id = session_id.as_bytes().to_vec();
    let request_id = request_id.as_bytes().to_vec();
    let row = sqlx::query!(
        "SELECT command_identity FROM session_execution_attempts
         WHERE session_id = ? AND request_id = ?",
        session_id,
        request_id,
    )
    .fetch_optional(&mut **transaction)
    .await
    .map_err(database_error)?;
    row.map(|row| {
        let identity: [u8; 32] = row.command_identity.try_into().map_err(|_bytes| {
            session_sqlite_err!(InvalidData, "execution attempt identity has invalid length")
        })?;
        Ok(CommandIdentity::from_bytes(identity))
    })
    .transpose()
}

async fn insert_idempotency(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: SessionId,
    key: IdempotencyKey,
    event_sequence: u64,
) -> Result<(), Error> {
    let session_id = session_id.as_bytes().to_vec();
    let request_id = key.request_id().as_bytes().to_vec();
    let command_identity = key.command_identity().as_bytes().to_vec();
    let event_sequence = i64::try_from(event_sequence).map_err(|error| {
        session_sqlite_err!(
            InvalidData,
            "idempotency event sequence exceeds SQLite range",
            error,
        )
    })?;
    sqlx::query!(
        "INSERT INTO session_idempotency
         (session_id, request_id, command_identity, outcome, event_sequence)
         VALUES (?, ?, ?, 'event', ?)",
        session_id,
        request_id,
        command_identity,
        event_sequence,
    )
    .execute(&mut **transaction)
    .await
    .map_err(|error| {
        classified_database_error(error, "could not persist the command idempotency record")
    })?;
    Ok(())
}
