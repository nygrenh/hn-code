//! SQLite implementation of the [`QueueRepository`] port.
//!
//! Every mutating operation runs inside `BEGIN IMMEDIATE`, matching the
//! session repository's convention for serializing independently pooled
//! writers before any queue state is read. `queue_metadata` holds two
//! monotonic counters (`revision`, `next_change_sequence`) plus the position
//! cursor `next_position`; every counter is stored as the last-assigned
//! value so the next assignment is always `value + 1`.
use crate::prelude::*;

use super::{begin_immediate_write, classified_database_error, database_error};
use crate::rows::{
    QueueChangeRow, QueueItemFullRow, QueueItemSummaryRow, command_identity_from_bytes,
    encode_queue_arguments, encode_queue_environment, positive_u64,
    queue_item_detail_from_full_row, queue_lease_fence_from_i64, row_to_queue_change,
    row_to_queue_item_summary, session_queue_error, timestamp_from_columns,
};
use base::BoxFuture;
use session::{
    IdempotencyKey, MAX_QUEUE_CHANGE_PAGE_ITEMS, MAX_QUEUE_LIST_PAGE_ITEMS,
    MAX_QUEUE_WAITING_ITEMS, MAX_QUEUE_WAITING_PAYLOAD_BYTES, QueueChange, QueueChangePage,
    QueueChangeSequence, QueueChangesResult, QueueClaim, QueueCompletionOutcome,
    QueueEditOperation, QueueEnqueueRequest, QueueEnqueueResult, QueueItemId, QueueItemKind,
    QueueItemPayload, QueueItemState, QueueLeaseFence, QueueListPage, QueueRepository,
    QueueRepositoryErrorKind, QueueRevision, QueueWorkerId,
};
use sqlx::{Sqlite, Transaction};
use time_base::Timestamp;

/// The number of most recent queue changes retained for resumable replay. A
/// cursor older than this many changes behind the head triggers
/// [`QueueChangesResult::SnapshotRequired`].
const QUEUE_CHANGE_RETENTION: i64 = 256;

struct QueueMetadataRow {
    revision: i64,
    next_change_sequence: i64,
}

async fn load_queue_metadata(tx: &mut Transaction<'_, Sqlite>) -> Result<QueueMetadataRow, Error> {
    let row = sqlx::query!(
        "SELECT revision, next_change_sequence FROM queue_metadata WHERE singleton = 1"
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(database_error)?;
    Ok(QueueMetadataRow {
        revision: row.revision,
        next_change_sequence: row.next_change_sequence,
    })
}

async fn bump_queue_revision(tx: &mut Transaction<'_, Sqlite>) -> Result<i64, Error> {
    let row = sqlx::query!(
        "UPDATE queue_metadata SET revision = revision + 1 WHERE singleton = 1
         RETURNING revision"
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(database_error)?;
    Ok(row.revision)
}

async fn next_queue_position(tx: &mut Transaction<'_, Sqlite>) -> Result<i64, Error> {
    let row = sqlx::query!(
        "UPDATE queue_metadata SET next_position = next_position + 1 WHERE singleton = 1
         RETURNING next_position"
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(database_error)?;
    Ok(row.next_position)
}

async fn next_queue_change_sequence(tx: &mut Transaction<'_, Sqlite>) -> Result<i64, Error> {
    let row = sqlx::query!(
        "UPDATE queue_metadata SET next_change_sequence = next_change_sequence + 1
         WHERE singleton = 1 RETURNING next_change_sequence"
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(database_error)?;
    Ok(row.next_change_sequence)
}

fn queue_revision_from_i64(value: i64) -> Result<QueueRevision, Error> {
    let value = positive_u64(value, "queue revision")?;
    QueueRevision::new(value).map_err(session_queue_error)
}

fn i64_from_revision(revision: QueueRevision) -> Result<i64, Error> {
    i64::try_from(revision.value()).map_err(|error| {
        session_sqlite_err!(InvalidData, "queue revision exceeds SQLite range", error,)
    })
}

/// Records one durable queue change for `row`'s current state and prunes the
/// feed to [`QUEUE_CHANGE_RETENTION`] most recent entries. Also evicts any
/// `queue_edit_receipts` rows referencing a pruned `change_sequence`, since
/// that column has an FK into `queue_changes` with no `ON DELETE` action.
async fn record_queue_change(
    tx: &mut Transaction<'_, Sqlite>,
    row: &QueueItemFullRow,
    queue_revision: i64,
) -> Result<QueueChange, Error> {
    let change_sequence = next_queue_change_sequence(tx).await?;
    sqlx::query!(
        "INSERT INTO queue_changes
         (change_sequence, item_id, session_id, request_id, kind, state, position,
          item_revision, queue_revision, created_seconds, created_nanos,
          updated_seconds, updated_nanos, terminal_event_sequence)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        change_sequence,
        row.item_id,
        row.session_id,
        row.request_id,
        row.kind,
        row.state,
        row.position,
        row.item_revision,
        queue_revision,
        row.created_seconds,
        row.created_nanos,
        row.updated_seconds,
        row.updated_nanos,
        row.terminal_event_sequence,
    )
    .execute(&mut **tx)
    .await
    .map_err(database_error)?;

    if change_sequence > QUEUE_CHANGE_RETENTION {
        let floor = change_sequence - QUEUE_CHANGE_RETENTION;
        // Evict receipts referencing rows about to be pruned first, or the
        // `queue_changes` delete below would violate their foreign key.
        sqlx::query!(
            "DELETE FROM queue_edit_receipts WHERE change_sequence <= ?",
            floor
        )
        .execute(&mut **tx)
        .await
        .map_err(database_error)?;
        sqlx::query!(
            "DELETE FROM queue_changes WHERE change_sequence <= ?",
            floor
        )
        .execute(&mut **tx)
        .await
        .map_err(database_error)?;
    }

    row_to_queue_change(QueueChangeRow {
        change_sequence,
        item_id: row.item_id.clone(),
        session_id: row.session_id.clone(),
        request_id: row.request_id.clone(),
        kind: row.kind.clone(),
        state: row.state.clone(),
        position: row.position,
        item_revision: row.item_revision,
        queue_revision,
        created_seconds: row.created_seconds,
        created_nanos: row.created_nanos,
        updated_seconds: row.updated_seconds,
        updated_nanos: row.updated_nanos,
        terminal_event_sequence: row.terminal_event_sequence,
    })
}

async fn load_full_row_by_item_id(
    tx: &mut Transaction<'_, Sqlite>,
    item_id_bytes: &[u8],
) -> Result<Option<QueueItemFullRow>, Error> {
    sqlx::query_as!(
        QueueItemFullRow,
        "SELECT item_id, session_id, request_id, command_identity, kind,
            message_content, execute_workspace, execute_revision, execute_program, execute_arguments,
            execute_directory, execute_environment, execute_timeout_ms, execute_output_limit,
            checkpoint_label, profile_name, position, state, item_revision, created_seconds, created_nanos, updated_seconds,
            updated_nanos, lease_fence, terminal_event_sequence
         FROM queue_items WHERE item_id = ?",
        item_id_bytes,
    )
    .fetch_optional(&mut **tx)
    .await
    .map_err(database_error)
}

async fn load_full_row_by_request_id(
    tx: &mut Transaction<'_, Sqlite>,
    request_id_bytes: &[u8],
) -> Result<Option<QueueItemFullRow>, Error> {
    sqlx::query_as!(
        QueueItemFullRow,
        "SELECT item_id, session_id, request_id, command_identity, kind,
            message_content, execute_workspace, execute_revision, execute_program, execute_arguments,
            execute_directory, execute_environment, execute_timeout_ms, execute_output_limit,
            checkpoint_label, profile_name, position, state, item_revision, created_seconds, created_nanos, updated_seconds,
            updated_nanos, lease_fence, terminal_event_sequence
         FROM queue_items WHERE request_id = ?",
        request_id_bytes,
    )
    .fetch_optional(&mut **tx)
    .await
    .map_err(database_error)
}

struct PayloadColumns {
    kind: &'static str,
    message_content: Option<String>,
    execute_workspace: Option<String>,
    execute_revision: Option<String>,
    execute_program: Option<String>,
    execute_arguments: Option<String>,
    execute_directory: Option<String>,
    execute_environment: Option<String>,
    execute_timeout_ms: Option<i64>,
    execute_output_limit: Option<i64>,
    checkpoint_label: Option<String>,
    profile_name: Option<String>,
}

fn payload_columns(payload: &QueueItemPayload) -> Result<PayloadColumns, Error> {
    match payload {
        QueueItemPayload::Message { content } => Ok(PayloadColumns {
            kind: QueueItemKind::Message.as_str(),
            message_content: Some(content.clone()),
            execute_workspace: None,
            execute_revision: None,
            execute_program: None,
            execute_arguments: None,
            execute_directory: None,
            execute_environment: None,
            execute_timeout_ms: None,
            execute_output_limit: None,
            checkpoint_label: None,
            profile_name: None,
        }),
        QueueItemPayload::Execute(execute) => {
            let timeout_ms = i64::try_from(execute.timeout_ms()).map_err(|error| {
                session_sqlite_err!(
                    InvalidData,
                    "queue execute timeout exceeds SQLite range",
                    error,
                )
            })?;
            let output_limit = i64::try_from(execute.output_limit()).map_err(|error| {
                session_sqlite_err!(
                    InvalidData,
                    "queue execute output limit exceeds SQLite range",
                    error,
                )
            })?;
            Ok(PayloadColumns {
                kind: QueueItemKind::Execute.as_str(),
                message_content: None,
                execute_workspace: Some(execute.workspace().to_owned()),
                execute_revision: Some(execute.revision().to_owned()),
                execute_program: Some(execute.program().to_owned()),
                execute_arguments: Some(encode_queue_arguments(execute.arguments())?),
                execute_directory: execute.directory().map(str::to_owned),
                execute_environment: Some(encode_queue_environment(execute.environment())?),
                execute_timeout_ms: Some(timeout_ms),
                execute_output_limit: Some(output_limit),
                checkpoint_label: None,
                profile_name: None,
            })
        }
        QueueItemPayload::CreateCheckpoint { label } => Ok(PayloadColumns {
            kind: QueueItemKind::CreateCheckpoint.as_str(),
            message_content: None,
            execute_workspace: None,
            execute_revision: None,
            execute_program: None,
            execute_arguments: None,
            execute_directory: None,
            execute_environment: None,
            execute_timeout_ms: None,
            execute_output_limit: None,
            checkpoint_label: Some(label.clone()),
            profile_name: None,
        }),
        QueueItemPayload::CompleteSession => Ok(PayloadColumns {
            kind: QueueItemKind::CompleteSession.as_str(),
            message_content: None,
            execute_workspace: None,
            execute_revision: None,
            execute_program: None,
            execute_arguments: None,
            execute_directory: None,
            execute_environment: None,
            execute_timeout_ms: None,
            execute_output_limit: None,
            checkpoint_label: None,
            profile_name: None,
        }),
        QueueItemPayload::SelectModelProfile { profile } => Ok(PayloadColumns {
            kind: QueueItemKind::SelectModelProfile.as_str(),
            message_content: None,
            execute_workspace: None,
            execute_revision: None,
            execute_program: None,
            execute_arguments: None,
            execute_directory: None,
            execute_environment: None,
            execute_timeout_ms: None,
            execute_output_limit: None,
            checkpoint_label: None,
            profile_name: Some(profile.clone()),
        }),
    }
}

impl SqliteSessionRepository {
    /// Loads one payload-bearing queue item without exposing persistence rows.
    pub async fn load_queue_item_detail(
        &self,
        item_id: QueueItemId,
    ) -> Result<Option<session::QueueItemDetail>, Error> {
        let item_id_bytes = item_id.into_uuid().as_bytes().to_vec();
        let mut tx = begin_immediate_write(&self.pool).await?;
        let row = load_full_row_by_item_id(&mut tx, &item_id_bytes).await?;
        let Some(row) = row else {
            tx.rollback().await.map_err(database_error)?;
            return Ok(None);
        };
        let metadata = load_queue_metadata(&mut tx).await?;
        tx.rollback().await.map_err(database_error)?;
        let revision = queue_revision_from_i64(metadata.revision)?;
        queue_item_detail_from_full_row(&row, revision).map(Some)
    }

    /// Acquires the database-wide worker lease, fencing every successor.
    pub async fn acquire_queue_worker(
        &self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> Result<Option<session::QueueWorkerLease>, Error> {
        let mut tx = begin_immediate_write(&self.pool).await?;
        let now = Timestamp::now_utc();
        let worker_id_text = worker_id.as_str().to_owned();
        let lease_until_seconds = lease_until.unix_timestamp();
        let lease_until_nanos = i64::from(lease_until.nanosecond());
        let now_seconds = now.unix_timestamp();
        let now_nanos = i64::from(now.nanosecond());
        let worker_id_match = worker_id_text.clone();
        let row = sqlx::query!(
            "UPDATE queue_worker_lease
             SET worker_id = ?, lease_fence = lease_fence + 1,
                 lease_until_seconds = ?, lease_until_nanos = ?
             WHERE singleton = 1
               AND (worker_id IS NULL OR (lease_until_seconds, lease_until_nanos) <= (?, ?)
                    OR worker_id = ?)
             RETURNING lease_fence",
            worker_id_text,
            lease_until_seconds,
            lease_until_nanos,
            now_seconds,
            now_nanos,
            worker_id_match,
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(database_error)?;
        let Some(row) = row else {
            tx.rollback().await.map_err(database_error)?;
            return Ok(None);
        };
        tx.commit().await.map_err(database_error)?;
        let fence = QueueLeaseFence::new(positive_u64(row.lease_fence, "worker lease fence")?)
            .map_err(session_queue_error)?;
        Ok(Some(session::QueueWorkerLease::new(
            worker_id,
            fence,
            lease_until,
        )))
    }

    /// Reads the current worker lease row without acquiring or renewing it.
    /// Diagnostic only; see [`QueueRepository::peek_worker_lease`].
    pub async fn peek_queue_worker_lease(
        &self,
    ) -> Result<Option<session::QueueWorkerLease>, Error> {
        let row = sqlx::query!(
            "SELECT worker_id, lease_fence, lease_until_seconds, lease_until_nanos
             FROM queue_worker_lease WHERE singleton = 1"
        )
        .fetch_one(&self.pool)
        .await
        .map_err(database_error)?;
        let Some(worker_id_text) = row.worker_id else {
            return Ok(None);
        };
        let lease_until_seconds = row.lease_until_seconds.ok_or_else(|| {
            session_sqlite_err!(InvalidData, "worker lease is missing its expiry")
        })?;
        let lease_until_nanos = row.lease_until_nanos.ok_or_else(|| {
            session_sqlite_err!(InvalidData, "worker lease is missing its expiry")
        })?;
        let lease_until = timestamp_from_columns(lease_until_seconds, lease_until_nanos)?;
        let worker_id = QueueWorkerId::new(worker_id_text).map_err(session_queue_error)?;
        let fence = QueueLeaseFence::new(positive_u64(row.lease_fence, "worker lease fence")?)
            .map_err(session_queue_error)?;
        Ok(Some(session::QueueWorkerLease::new(
            worker_id,
            fence,
            lease_until,
        )))
    }

    /// Releases the database-wide worker lease only when fenced by its owner.
    pub async fn release_queue_worker(
        &self,
        lease: session::QueueWorkerLease,
    ) -> Result<(), Error> {
        let mut tx = begin_immediate_write(&self.pool).await?;
        let worker_id_text = lease.worker_id().as_str().to_owned();
        let fence = i64::try_from(lease.fence().value()).map_err(|error| {
            session_sqlite_err!(
                InvalidData,
                "worker lease fence exceeds SQLite range",
                error
            )
        })?;
        sqlx::query!(
            "UPDATE queue_worker_lease SET worker_id = NULL,
                    lease_until_seconds = NULL, lease_until_nanos = NULL
             WHERE singleton = 1 AND worker_id = ? AND lease_fence = ?",
            worker_id_text,
            fence,
        )
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;
        tx.commit().await.map_err(database_error)
    }

    /// Atomically enqueues a new queue item, or idempotently returns a prior
    /// commit for the same request identifier.
    ///
    /// # Errors
    ///
    /// See [`QueueRepository::enqueue_or_load`].
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub async fn enqueue_or_load_queue_item(
        &self,
        key: IdempotencyKey,
        request: QueueEnqueueRequest,
    ) -> Result<QueueEnqueueResult, Error> {
        let mut tx = begin_immediate_write(&self.pool).await?;
        let request_id_bytes = key.request_id().as_bytes().to_vec();
        if let Some(existing) = load_full_row_by_request_id(&mut tx, &request_id_bytes).await? {
            let stored_identity = command_identity_from_bytes(&existing.command_identity)?;
            if stored_identity != key.command_identity() {
                return Err(session_sqlite_err!(
                    Conflict,
                    "queue request ID was already used for a different command",
                ));
            }
            let metadata = load_queue_metadata(&mut tx).await?;
            let queue_revision = queue_revision_from_i64(metadata.revision)?;
            let detail = queue_item_detail_from_full_row(&existing, queue_revision)?;
            tx.rollback().await.map_err(database_error)?;
            return Ok(QueueEnqueueResult::new(detail, true));
        }

        let capacity = sqlx::query!(
            "SELECT COUNT(*) AS \"count!: i64\",\n                    COALESCE(SUM(CASE\n                        WHEN kind = 'message' THEN length(message_content)\n                        WHEN kind = 'execute' THEN length(execute_workspace) + length(execute_revision)\n                            + length(execute_program) + length(execute_arguments)\n                            + COALESCE(length(execute_directory), 0)\n                            + length(execute_environment)\n                        WHEN kind = 'create_checkpoint' THEN length(checkpoint_label)\n                        WHEN kind = 'select_model_profile' THEN length(profile_name)\n                        ELSE 0 END), 0) AS \"bytes!: i64\"\n             FROM queue_items WHERE state = 'queued'"
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(database_error)?;
        let payload_bytes = i64::try_from(request.payload().payload_bytes()).map_err(|error| {
            session_sqlite_err!(
                InvalidData,
                "queue payload size exceeds SQLite range",
                error
            )
        })?;
        if capacity.count >= i64::try_from(MAX_QUEUE_WAITING_ITEMS).unwrap_or(i64::MAX)
            || capacity.bytes
                > i64::try_from(MAX_QUEUE_WAITING_PAYLOAD_BYTES).unwrap_or(i64::MAX) - payload_bytes
        {
            return Err(session_sqlite_err!(Resource, "queue capacity exceeded"));
        }

        let item_id_bytes = request.item_id().as_bytes().to_vec();
        let session_id_bytes = request.session_id().as_bytes().to_vec();
        let command_identity_bytes = key.command_identity().as_bytes().to_vec();
        let columns = payload_columns(request.payload())?;
        let position = next_queue_position(&mut tx).await?;
        let now = Timestamp::now_utc();
        let now_seconds = now.unix_timestamp();
        let now_nanos = i64::from(now.nanosecond());
        let item_revision: i64 = 1;

        sqlx::query!(
            "INSERT INTO queue_items
             (item_id, session_id, request_id, command_identity,
              kind, message_content, execute_workspace, execute_revision, execute_program,
              execute_arguments, execute_directory, execute_environment, execute_timeout_ms,
              execute_output_limit, checkpoint_label, profile_name, position, state, item_revision,
              created_seconds, created_nanos, updated_seconds, updated_nanos)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'queued', ?, ?, ?, ?, ?)",
            item_id_bytes,
            session_id_bytes,
            request_id_bytes,
            command_identity_bytes,
            columns.kind,
            columns.message_content,
            columns.execute_workspace,
            columns.execute_revision,
            columns.execute_program,
            columns.execute_arguments,
            columns.execute_directory,
            columns.execute_environment,
            columns.execute_timeout_ms,
            columns.execute_output_limit,
            columns.checkpoint_label,
            columns.profile_name,
            position,
            item_revision,
            now_seconds,
            now_nanos,
            now_seconds,
            now_nanos,
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            classified_database_error(error, "queue item already exists or could not be stored")
        })?;

        let new_queue_revision_value = bump_queue_revision(&mut tx).await?;
        let row = load_full_row_by_item_id(&mut tx, &item_id_bytes)
            .await?
            .ok_or_else(|| session_sqlite_err!(InvalidData, "queue item vanished after insert"))?;
        record_queue_change(&mut tx, &row, new_queue_revision_value).await?;
        let queue_revision = queue_revision_from_i64(new_queue_revision_value)?;
        let detail = queue_item_detail_from_full_row(&row, queue_revision)?;
        tx.commit().await.map_err(database_error)?;
        Ok(QueueEnqueueResult::new(detail, false))
    }

    /// Lists queue items ordered by ascending `(position, item_id)`, bounded
    /// and cursor-paginated.
    ///
    /// # Errors
    ///
    /// See [`QueueRepository::list`].
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub async fn list_queue_items(
        &self,
        after: Option<QueueItemId>,
        page_items: usize,
    ) -> Result<QueueListPage, Error> {
        if page_items == 0 || page_items > MAX_QUEUE_LIST_PAGE_ITEMS {
            return Err(session_sqlite_err!(
                Conflict,
                "queue list page size exceeds its configured limit",
            ));
        }
        let mut tx = self.pool.begin().await.map_err(database_error)?;
        let metadata = load_queue_metadata(&mut tx).await?;
        let queue_revision = queue_revision_from_i64(metadata.revision)?;
        let query_limit = i64::try_from(page_items + 1).map_err(|error| {
            session_sqlite_err!(
                InvalidData,
                "queue list page limit exceeds SQLite range",
                error,
            )
        })?;

        let rows = if let Some(after) = after {
            let after_bytes = after.as_bytes().to_vec();
            let cursor = sqlx::query!(
                "SELECT position FROM queue_items WHERE item_id = ?",
                after_bytes,
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(database_error)?
            .ok_or_else(|| session_sqlite_err!(Conflict, "queue list cursor does not exist"))?;
            sqlx::query_as!(
                QueueItemSummaryRow,
                "SELECT item_id, session_id, request_id, kind, state, position, item_revision,
                        created_seconds, created_nanos, updated_seconds, updated_nanos,
                        terminal_event_sequence
                 FROM queue_items
                 WHERE (position, item_id) > (?, ?)
                 ORDER BY position, item_id
                 LIMIT ?",
                cursor.position,
                after_bytes,
                query_limit,
            )
            .fetch_all(&mut *tx)
            .await
            .map_err(database_error)?
        } else {
            sqlx::query_as!(
                QueueItemSummaryRow,
                "SELECT item_id, session_id, request_id, kind, state, position, item_revision,
                        created_seconds, created_nanos, updated_seconds, updated_nanos,
                        terminal_event_sequence
                 FROM queue_items
                 ORDER BY position, item_id
                 LIMIT ?",
                query_limit,
            )
            .fetch_all(&mut *tx)
            .await
            .map_err(database_error)?
        };
        let has_more = rows.len() > page_items;
        let mut rows = rows;
        if has_more {
            rows.truncate(page_items);
        }
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            items.push(row_to_queue_item_summary(row, queue_revision)?);
        }
        let page = QueueListPage::new_with_cursor(
            items,
            queue_revision,
            QueueChangeSequence::new(u64::try_from(metadata.next_change_sequence).map_err(
                |error| session_sqlite_err!(InvalidData, "queue change sequence", error),
            )?),
            has_more,
        )
        .map_err(session_queue_error)?;
        tx.rollback().await.map_err(database_error)?;
        Ok(page)
    }

    /// Replays an edit committed under the same request identity, or applies
    /// it once and records the resulting change for uncertain-response retry.
    pub async fn apply_queue_edit_idempotent(
        &self,
        key: IdempotencyKey,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        operation: QueueEditOperation,
    ) -> Result<QueueChange, Error> {
        let request_id = key.request_id().into_uuid().as_bytes().to_vec();
        let identity = key.command_identity().as_bytes().to_vec();
        {
            let mut tx = begin_immediate_write(&self.pool).await?;
            if let Some(receipt) = sqlx::query!(
                "SELECT command_identity, change_sequence FROM queue_edit_receipts WHERE request_id = ?",
                request_id,
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(database_error)?
            {
                if receipt.command_identity != identity {
                    return Err(session_sqlite_err!(Conflict, "queue edit request identity conflict"));
                }
                let row = sqlx::query_as!(
                    QueueChangeRow,
                    "SELECT change_sequence, item_id, session_id, request_id, kind, state,
                            position, item_revision, queue_revision, created_seconds, created_nanos,
                            updated_seconds, updated_nanos, terminal_event_sequence
                     FROM queue_changes WHERE change_sequence = ?",
                    receipt.change_sequence,
                )
                .fetch_one(&mut *tx)
                .await
                .map_err(database_error)?;
                return row_to_queue_change(row);
            }
            tx.rollback().await.map_err(database_error)?;
        }

        let change = self
            .apply_queue_edit(
                item_id,
                expected_queue_revision,
                expected_item_revision,
                operation,
            )
            .await?;
        let mut tx = begin_immediate_write(&self.pool).await?;
        let change_sequence = i64::try_from(change.sequence().value()).map_err(|error| {
            session_sqlite_err!(
                InvalidData,
                "queue edit sequence exceeds SQLite range",
                error
            )
        })?;
        sqlx::query!(
            "INSERT INTO queue_edit_receipts (request_id, command_identity, change_sequence)
             VALUES (?, ?, ?)",
            request_id,
            identity,
            change_sequence,
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| classified_database_error(error, "queue edit receipt conflicts"))?;
        tx.commit().await.map_err(database_error)?;
        Ok(change)
    }

    /// Atomically applies one edit to a queued item under revision
    /// preconditions.
    ///
    /// # Errors
    ///
    /// See [`QueueRepository::apply_edit`].
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub async fn apply_queue_edit(
        &self,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        operation: QueueEditOperation,
    ) -> Result<QueueChange, Error> {
        let mut tx = begin_immediate_write(&self.pool).await?;
        let item_id_bytes = item_id.as_bytes().to_vec();
        let row = load_full_row_by_item_id(&mut tx, &item_id_bytes)
            .await?
            .ok_or_else(|| session_sqlite_err!(NotFound, "queue item does not exist"))?;
        let metadata = load_queue_metadata(&mut tx).await?;
        let current_queue_revision = queue_revision_from_i64(metadata.revision)?;
        let current_item_revision = queue_revision_from_i64(row.item_revision)?;
        let current_state = row.state()?;

        if current_state != QueueItemState::Queued {
            return Err(session_sqlite_err!(
                Conflict,
                "queue item is not editable in its current state",
            ));
        }
        if current_queue_revision != expected_queue_revision
            || current_item_revision != expected_item_revision
        {
            return Err(session_sqlite_err!(
                Conflict,
                "queue edit revision is stale"
            ));
        }
        if matches!(operation, QueueEditOperation::Cancel) {
            current_state
                .transition(QueueItemState::Cancelled)
                .map_err(session_queue_error)?;
        }

        let new_item_revision = current_item_revision.next().map_err(session_queue_error)?;
        let item_revision_i64 = i64_from_revision(new_item_revision)?;
        let now = Timestamp::now_utc();
        let now_seconds = now.unix_timestamp();
        let now_nanos = i64::from(now.nanosecond());

        match operation {
            QueueEditOperation::Move { position } => {
                let position_value = i64::try_from(position.value()).map_err(|error| {
                    session_sqlite_err!(InvalidData, "queue position exceeds SQLite range", error,)
                })?;
                sqlx::query!(
                    "UPDATE queue_items
                     SET position = ?, item_revision = ?, updated_seconds = ?, updated_nanos = ?
                     WHERE item_id = ?",
                    position_value,
                    item_revision_i64,
                    now_seconds,
                    now_nanos,
                    item_id_bytes,
                )
                .execute(&mut *tx)
                .await
                .map_err(database_error)?;
            }
            QueueEditOperation::MoveRelative { anchor } => {
                let position_value = match anchor {
                    session::QueueMoveAnchor::Head => 1,
                    session::QueueMoveAnchor::Tail => i64::MAX,
                    session::QueueMoveAnchor::Before(target)
                    | session::QueueMoveAnchor::After(target) => {
                        if target.into_uuid().as_bytes().as_slice() == item_id_bytes.as_slice() {
                            return Err(session_sqlite_err!(
                                InvalidData,
                                "queue item cannot move relative to itself"
                            ));
                        }
                        let target =
                            load_full_row_by_item_id(&mut tx, target.into_uuid().as_bytes())
                                .await?
                                .ok_or_else(|| {
                                    session_sqlite_err!(Conflict, "queue move anchor was not found")
                                })?;
                        let target = target.position;
                        if matches!(anchor, session::QueueMoveAnchor::Before(_)) {
                            target.saturating_sub(1)
                        } else {
                            target.saturating_add(1)
                        }
                    }
                };
                if position_value < 1 {
                    return Err(session_sqlite_err!(
                        Conflict,
                        "queue move anchor is at the head"
                    ));
                }
                sqlx::query!(
                    "UPDATE queue_items
                     SET position = ?, item_revision = ?, updated_seconds = ?, updated_nanos = ?
                     WHERE item_id = ?",
                    position_value,
                    item_revision_i64,
                    now_seconds,
                    now_nanos,
                    item_id_bytes,
                )
                .execute(&mut *tx)
                .await
                .map_err(database_error)?;
            }
            QueueEditOperation::Replace { ref payload } => {
                let columns = payload_columns(payload)?;
                sqlx::query!(
                    "UPDATE queue_items
                     SET kind = ?, message_content = ?, execute_workspace = ?,
                         execute_revision = ?, execute_program = ?, execute_arguments = ?,
                         execute_directory = ?, execute_environment = ?, execute_timeout_ms = ?,
                         execute_output_limit = ?, item_revision = ?,
                         updated_seconds = ?, updated_nanos = ?
                     WHERE item_id = ?",
                    columns.kind,
                    columns.message_content,
                    columns.execute_workspace,
                    columns.execute_revision,
                    columns.execute_program,
                    columns.execute_arguments,
                    columns.execute_directory,
                    columns.execute_environment,
                    columns.execute_timeout_ms,
                    columns.execute_output_limit,
                    item_revision_i64,
                    now_seconds,
                    now_nanos,
                    item_id_bytes,
                )
                .execute(&mut *tx)
                .await
                .map_err(database_error)?;
            }
            QueueEditOperation::Cancel => {
                sqlx::query!(
                    "UPDATE queue_items
                     SET state = 'cancelled', item_revision = ?,
                         updated_seconds = ?, updated_nanos = ?
                     WHERE item_id = ?",
                    item_revision_i64,
                    now_seconds,
                    now_nanos,
                    item_id_bytes,
                )
                .execute(&mut *tx)
                .await
                .map_err(database_error)?;
            }
        }

        let new_queue_revision_value = bump_queue_revision(&mut tx).await?;
        let updated_row = load_full_row_by_item_id(&mut tx, &item_id_bytes)
            .await?
            .ok_or_else(|| session_sqlite_err!(InvalidData, "queue item vanished after edit"))?;
        let change = record_queue_change(&mut tx, &updated_row, new_queue_revision_value).await?;
        tx.commit().await.map_err(database_error)?;
        Ok(change)
    }

    /// Atomically claims exactly one queued head item.
    ///
    /// # Errors
    ///
    /// See [`QueueRepository::claim_next`].
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub async fn claim_next_queue_item(
        &self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> Result<Option<QueueClaim>, Error> {
        let mut tx = begin_immediate_write(&self.pool).await?;
        let head = sqlx::query!(
            "SELECT item_id FROM queue_items
             WHERE state = 'queued'
             ORDER BY position, item_id
             LIMIT 1"
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(database_error)?;
        let Some(head) = head else {
            tx.rollback().await.map_err(database_error)?;
            return Ok(None);
        };
        let item_id_bytes = head.item_id;
        let row = load_full_row_by_item_id(&mut tx, &item_id_bytes)
            .await?
            .ok_or_else(|| session_sqlite_err!(InvalidData, "claimed queue item vanished"))?;

        let current_item_revision = queue_revision_from_i64(row.item_revision)?;
        let new_item_revision = current_item_revision.next().map_err(session_queue_error)?;
        let item_revision_i64 = i64_from_revision(new_item_revision)?;
        let previous_fence = row.lease_fence.unwrap_or(0);
        let new_fence = previous_fence
            .checked_add(1)
            .ok_or_else(|| session_sqlite_err!(InvalidData, "queue lease fence overflowed"))?;

        let now = Timestamp::now_utc();
        let now_seconds = now.unix_timestamp();
        let now_nanos = i64::from(now.nanosecond());
        let lease_until_seconds = lease_until.unix_timestamp();
        let lease_until_nanos = i64::from(lease_until.nanosecond());
        let worker_id_str = worker_id.as_str().to_owned();

        sqlx::query!(
            "UPDATE queue_items
             SET state = 'running', item_revision = ?, worker_id = ?, lease_fence = ?,
                 lease_until_seconds = ?, lease_until_nanos = ?,
                 updated_seconds = ?, updated_nanos = ?
             WHERE item_id = ?",
            item_revision_i64,
            worker_id_str,
            new_fence,
            lease_until_seconds,
            lease_until_nanos,
            now_seconds,
            now_nanos,
            item_id_bytes,
        )
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;

        let new_queue_revision_value = bump_queue_revision(&mut tx).await?;
        let updated_row = load_full_row_by_item_id(&mut tx, &item_id_bytes)
            .await?
            .ok_or_else(|| session_sqlite_err!(InvalidData, "queue item vanished after claim"))?;
        let queue_revision = queue_revision_from_i64(new_queue_revision_value)?;
        let detail = queue_item_detail_from_full_row(&updated_row, queue_revision)?;
        record_queue_change(&mut tx, &updated_row, new_queue_revision_value).await?;
        tx.commit().await.map_err(database_error)?;

        let fence = queue_lease_fence_from_i64(new_fence)?;
        Ok(Some(QueueClaim::new(detail, worker_id, fence, lease_until)))
    }

    /// Atomically records a terminal outcome for the active claim on
    /// `item_id`.
    ///
    /// # Errors
    ///
    /// See [`QueueRepository::complete_claim`].
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub async fn complete_queue_claim(
        &self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
        outcome: QueueCompletionOutcome,
    ) -> Result<QueueChange, Error> {
        let mut tx = begin_immediate_write(&self.pool).await?;
        let item_id_bytes = item_id.as_bytes().to_vec();
        let row = load_full_row_by_item_id(&mut tx, &item_id_bytes)
            .await?
            .ok_or_else(|| session_sqlite_err!(NotFound, "queue item does not exist"))?;
        let current_state = row.state()?;
        if current_state != QueueItemState::Running {
            return Err(session_sqlite_err!(
                Conflict,
                "queue item is not currently running",
            ));
        }
        let stored_fence = row.lease_fence()?.ok_or_else(|| {
            session_sqlite_err!(InvalidData, "running queue item is missing its lease fence")
        })?;
        if stored_fence != fence {
            return Err(session_sqlite_err!(
                Conflict,
                "queue completion fence is stale"
            ));
        }

        let current_item_revision = queue_revision_from_i64(row.item_revision)?;
        let new_item_revision = current_item_revision.next().map_err(session_queue_error)?;
        let item_revision_i64 = i64_from_revision(new_item_revision)?;

        let (target_state, terminal_event_sequence, failure_class) = match &outcome {
            QueueCompletionOutcome::Succeeded {
                terminal_event_sequence,
            } => {
                let sequence = i64::try_from(*terminal_event_sequence).map_err(|error| {
                    session_sqlite_err!(
                        InvalidData,
                        "queue terminal event sequence exceeds SQLite range",
                        error,
                    )
                })?;
                (QueueItemState::Succeeded, Some(sequence), None)
            }
            QueueCompletionOutcome::Failed {
                terminal_event_sequence,
            } => {
                let sequence = terminal_event_sequence
                    .map(|value| {
                        i64::try_from(value).map_err(|error| {
                            session_sqlite_err!(
                                InvalidData,
                                "queue terminal event sequence exceeds SQLite range",
                                error,
                            )
                        })
                    })
                    .transpose()?;
                (QueueItemState::Failed, sequence, Some("safe"))
            }
            QueueCompletionOutcome::Unknown => (QueueItemState::Unknown, None, Some("uncertain")),
        };
        current_state
            .transition(target_state)
            .map_err(session_queue_error)?;

        let now = Timestamp::now_utc();
        let now_seconds = now.unix_timestamp();
        let now_nanos = i64::from(now.nanosecond());
        let target_state_str = target_state.as_str();
        sqlx::query!(
            "UPDATE queue_items
             SET state = ?, item_revision = ?, terminal_event_sequence = ?, failure_class = ?,
                 worker_id = NULL, lease_fence = NULL,
                 lease_until_seconds = NULL, lease_until_nanos = NULL,
                 updated_seconds = ?, updated_nanos = ?
             WHERE item_id = ?",
            target_state_str,
            item_revision_i64,
            terminal_event_sequence,
            failure_class,
            now_seconds,
            now_nanos,
            item_id_bytes,
        )
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;

        let new_queue_revision_value = bump_queue_revision(&mut tx).await?;
        let updated_row = load_full_row_by_item_id(&mut tx, &item_id_bytes)
            .await?
            .ok_or_else(|| {
                session_sqlite_err!(InvalidData, "queue item vanished after completion")
            })?;
        let change = record_queue_change(&mut tx, &updated_row, new_queue_revision_value).await?;
        tx.commit().await.map_err(database_error)?;
        Ok(change)
    }

    /// Atomically recovers every claim whose lease has expired as of `now`,
    /// one transaction per recovered item.
    ///
    /// # Errors
    ///
    /// See [`QueueRepository::recover_expired_claims`].
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub async fn recover_expired_queue_claims(
        &self,
        now: Timestamp,
    ) -> Result<Vec<QueueChange>, Error> {
        let now_seconds = now.unix_timestamp();
        let now_nanos = i64::from(now.nanosecond());
        let mut changes = Vec::new();
        loop {
            let mut tx = begin_immediate_write(&self.pool).await?;
            let expired = sqlx::query!(
                "SELECT item_id FROM queue_items
                 WHERE state = 'running'
                   AND (lease_until_seconds, lease_until_nanos) <= (?, ?)
                 ORDER BY position, item_id
                 LIMIT 1",
                now_seconds,
                now_nanos,
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(database_error)?;
            let Some(expired) = expired else {
                tx.rollback().await.map_err(database_error)?;
                break;
            };
            let item_id_bytes = expired.item_id;
            let row = load_full_row_by_item_id(&mut tx, &item_id_bytes)
                .await?
                .ok_or_else(|| session_sqlite_err!(InvalidData, "expired queue claim vanished"))?;
            let kind = row
                .kind
                .parse::<QueueItemKind>()
                .map_err(session_queue_error)?;
            let current_item_revision = queue_revision_from_i64(row.item_revision)?;
            let new_item_revision = current_item_revision.next().map_err(session_queue_error)?;
            let item_revision_i64 = i64_from_revision(new_item_revision)?;

            // Recovery is a lease-expiry administrative reset, not a client
            // edit, so it does not go through `QueueItemState::transition`:
            // that graph allows `Running -> Unknown` but deliberately not
            // `Running -> Queued`, since a message reclaim is meant to look
            // like the item never left the queue.
            let target_state = match kind {
                QueueItemKind::Message => QueueItemState::Queued,
                QueueItemKind::Execute
                | QueueItemKind::CreateCheckpoint
                | QueueItemKind::CompleteSession
                | QueueItemKind::SelectModelProfile => QueueItemState::Unknown,
            };

            if target_state == QueueItemState::Queued {
                sqlx::query!(
                    "UPDATE queue_items
                     SET state = 'queued', item_revision = ?,
                         worker_id = NULL, lease_fence = NULL,
                         lease_until_seconds = NULL, lease_until_nanos = NULL,
                         updated_seconds = ?, updated_nanos = ?
                     WHERE item_id = ?",
                    item_revision_i64,
                    now_seconds,
                    now_nanos,
                    item_id_bytes,
                )
                .execute(&mut *tx)
                .await
                .map_err(database_error)?;
            } else {
                sqlx::query!(
                    "UPDATE queue_items
                     SET state = 'unknown', item_revision = ?, failure_class = 'uncertain',
                         worker_id = NULL, lease_fence = NULL,
                         lease_until_seconds = NULL, lease_until_nanos = NULL,
                         updated_seconds = ?, updated_nanos = ?
                     WHERE item_id = ?",
                    item_revision_i64,
                    now_seconds,
                    now_nanos,
                    item_id_bytes,
                )
                .execute(&mut *tx)
                .await
                .map_err(database_error)?;
            }

            let new_queue_revision_value = bump_queue_revision(&mut tx).await?;
            let updated_row = load_full_row_by_item_id(&mut tx, &item_id_bytes)
                .await?
                .ok_or_else(|| {
                    session_sqlite_err!(InvalidData, "queue item vanished after recovery")
                })?;
            let change =
                record_queue_change(&mut tx, &updated_row, new_queue_revision_value).await?;
            tx.commit().await.map_err(database_error)?;
            changes.push(change);
        }
        Ok(changes)
    }

    /// Loads a bounded, ordered page of the queue change feed after `after`.
    ///
    /// # Errors
    ///
    /// See [`QueueRepository::changes_after`].
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub async fn queue_changes_after(
        &self,
        after: QueueChangeSequence,
        page_items: usize,
    ) -> Result<QueueChangesResult, Error> {
        if page_items == 0 || page_items > MAX_QUEUE_CHANGE_PAGE_ITEMS {
            return Err(session_sqlite_err!(
                Conflict,
                "queue change page size exceeds its configured limit",
            ));
        }
        let mut tx = self.pool.begin().await.map_err(database_error)?;
        let after_value = i64::try_from(after.value()).map_err(|error| {
            session_sqlite_err!(
                InvalidData,
                "queue change cursor exceeds SQLite range",
                error,
            )
        })?;
        let floor: Option<i64> =
            sqlx::query_scalar!("SELECT MIN(change_sequence) AS \"floor: i64\" FROM queue_changes")
                .fetch_one(&mut *tx)
                .await
                .map_err(database_error)?;
        if let Some(floor) = floor
            && after_value + 1 < floor
        {
            tx.rollback().await.map_err(database_error)?;
            return Ok(QueueChangesResult::SnapshotRequired);
        }

        let query_limit = i64::try_from(page_items + 1).map_err(|error| {
            session_sqlite_err!(
                InvalidData,
                "queue change page limit exceeds SQLite range",
                error,
            )
        })?;
        let rows = sqlx::query_as!(
            QueueChangeRow,
            "SELECT change_sequence, item_id, session_id, request_id, kind, state, position,
                    item_revision, queue_revision, created_seconds, created_nanos,
                    updated_seconds, updated_nanos, terminal_event_sequence
             FROM queue_changes
             WHERE change_sequence > ?
             ORDER BY change_sequence
             LIMIT ?",
            after_value,
            query_limit,
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(database_error)?;
        let has_more = rows.len() > page_items;
        let mut rows = rows;
        if has_more {
            rows.truncate(page_items);
        }
        let mut changes = Vec::with_capacity(rows.len());
        for row in rows {
            changes.push(row_to_queue_change(row)?);
        }
        let page = QueueChangePage::new(changes, has_more).map_err(session_queue_error)?;
        tx.rollback().await.map_err(database_error)?;
        Ok(QueueChangesResult::Page(page))
    }
}

impl QueueRepository for SqliteSessionRepository {
    type Error = Error;

    fn classify_error(error: &Self::Error) -> QueueRepositoryErrorKind {
        if error.kind() == ErrorKind::Resource {
            QueueRepositoryErrorKind::Capacity
        } else {
            QueueRepositoryErrorKind::Other
        }
    }

    fn enqueue_or_load<'a>(
        &'a self,
        key: IdempotencyKey,
        request: QueueEnqueueRequest,
    ) -> BoxFuture<'a, Result<QueueEnqueueResult, Self::Error>> {
        Box::pin(self.enqueue_or_load_queue_item(key, request))
    }

    fn list<'a>(
        &'a self,
        after: Option<QueueItemId>,
        page_items: usize,
    ) -> BoxFuture<'a, Result<QueueListPage, Self::Error>> {
        Box::pin(self.list_queue_items(after, page_items))
    }

    fn apply_edit<'a>(
        &'a self,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        operation: QueueEditOperation,
    ) -> BoxFuture<'a, Result<QueueChange, Self::Error>> {
        Box::pin(self.apply_queue_edit(
            item_id,
            expected_queue_revision,
            expected_item_revision,
            operation,
        ))
    }

    fn apply_edit_idempotent<'a>(
        &'a self,
        key: IdempotencyKey,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        operation: QueueEditOperation,
    ) -> BoxFuture<'a, Result<QueueChange, Self::Error>> {
        Box::pin(self.apply_queue_edit_idempotent(
            key,
            item_id,
            expected_queue_revision,
            expected_item_revision,
            operation,
        ))
    }

    fn load_detail<'a>(
        &'a self,
        item_id: QueueItemId,
    ) -> BoxFuture<'a, Result<Option<session::QueueItemDetail>, Self::Error>> {
        Box::pin(self.load_queue_item_detail(item_id))
    }

    fn acquire_worker<'a>(
        &'a self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<session::QueueWorkerLease>, Self::Error>> {
        Box::pin(self.acquire_queue_worker(worker_id, lease_until))
    }

    fn peek_worker_lease<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<Option<session::QueueWorkerLease>, Self::Error>> {
        Box::pin(self.peek_queue_worker_lease())
    }

    fn release_worker<'a>(
        &'a self,
        lease: session::QueueWorkerLease,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(self.release_queue_worker(lease))
    }

    fn claim_next<'a>(
        &'a self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<QueueClaim>, Self::Error>> {
        Box::pin(self.claim_next_queue_item(worker_id, lease_until))
    }

    fn complete_claim<'a>(
        &'a self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
        outcome: QueueCompletionOutcome,
    ) -> BoxFuture<'a, Result<QueueChange, Self::Error>> {
        Box::pin(self.complete_queue_claim(item_id, fence, outcome))
    }

    fn recover_expired_claims<'a>(
        &'a self,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<Vec<QueueChange>, Self::Error>> {
        Box::pin(self.recover_expired_queue_claims(now))
    }

    fn changes_after<'a>(
        &'a self,
        after: QueueChangeSequence,
        page_items: usize,
    ) -> BoxFuture<'a, Result<QueueChangesResult, Self::Error>> {
        Box::pin(self.queue_changes_after(after, page_items))
    }
}
