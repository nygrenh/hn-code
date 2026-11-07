//! One `SessionCommit`, applied in one transaction (S3-3 §3.5).
use crate::prelude::*;

use event_log::ChainHead;
use session::{
    AttemptChange, CommitReceipt, ConflictCurrent, Lease, SessionCommit, SessionMeta,
    StopTargetRecord,
};
use work_queue::{AttemptAction, ExecutionAttempt};

use crate::{
    SqliteSessionDb,
    blob::{hold_blob, register_blob, release_blob},
    columns::blob,
    error::{conflict, corrupt},
    idempotency::{check_unused, insert_record},
    lease::{check_fence, insert_lease},
    log::{append_event, last_event},
    meta::insert_meta,
    projection::{apply_change, insert_absent_workspace},
    queue::{apply_writes, insert_queue_meta},
    state::write_summary,
};

impl SqliteSessionDb {
    /// Writes a new session's first rows and its genesis commit.
    pub(crate) async fn write_new(
        &self,
        meta: SessionMeta,
        genesis: SessionCommit,
    ) -> StoreResult<()> {
        let mut tx = self.begin_write().await?;
        insert_meta(&mut tx, &meta).await?;
        insert_lease(&mut tx).await?;
        insert_queue_meta(&mut tx).await?;
        insert_absent_workspace(&mut tx).await?;
        apply_commit(&mut tx, &genesis).await?;
        tx.commit().await.sql(SessionEntity::Session)?;
        Ok(())
    }

    pub(crate) async fn write_commit(
        &self,
        lease: &Lease,
        commit: SessionCommit,
    ) -> StoreResult<CommitReceipt> {
        let mut tx = self.begin_write().await?;
        check_fence(&mut tx, lease, Some(commit.summary().last_activity_at)).await?;
        let receipt = apply_commit(&mut tx, &commit).await?;
        tx.commit().await.sql(SessionEntity::Session)?;
        Ok(receipt)
    }
}

/// Checks `expected_head`, then writes everything; events come before their anchored rows.
async fn apply_commit(
    conn: &mut SqliteConnection,
    commit: &SessionCommit,
) -> StoreResult<CommitReceipt> {
    check_head(conn, commit.expected_head()).await?;
    if let Some(record) = commit.idempotency() {
        check_unused(conn, record).await?;
    }
    for registration in commit.blobs() {
        register_blob(conn, registration).await?;
    }
    let mut seqs = Vec::with_capacity(commit.events().len());
    for event in commit.events() {
        append_event(conn, event).await?;
        seqs.push(event.record.record().seq());
    }
    for change in commit.projection().changes() {
        apply_change(conn, change).await?;
    }
    let change_seqs = apply_writes(conn, commit.queue()).await?;
    for target in commit.stop_targets() {
        insert_stop_target(conn, target).await?;
    }
    for change in commit.attempts() {
        apply_attempt(conn, change).await?;
    }
    for hold in commit.blob_holds() {
        hold_blob(conn, hold).await?;
    }
    for release in commit.blob_releases() {
        release_blob(conn, release).await?;
    }
    if let Some(record) = commit.idempotency() {
        insert_record(conn, record).await?;
    }
    write_summary(conn, commit.summary()).await?;
    Ok(CommitReceipt {
        seqs,
        change_seqs,
        summary_version: commit.summary().summary_version,
    })
}

/// A moved head is a conflict; `None` holds only while the log is empty.
async fn check_head(conn: &mut SqliteConnection, expected: Option<&ChainHead>) -> StoreResult<()> {
    let current = last_event(conn).await?;
    let same = match (expected, current) {
        (None, None) => true,
        (Some(expected), Some((seq, hash))) => expected.seq() == seq && expected.hash() == hash,
        _ => false,
    };
    if same {
        Ok(())
    } else {
        Err(conflict(
            SessionEntity::Event,
            "head",
            ConflictCurrent::Unspecified,
            "the event log head moved",
        ))
    }
}

async fn insert_stop_target(
    conn: &mut SqliteConnection,
    target: &StopTargetRecord,
) -> StoreResult<()> {
    let stop = blob(&target.stop_item);
    let item = blob(&target.target_item);
    let prior = target.prior.as_str();
    let result = target.result.as_str();
    sqlx::query!(
        "INSERT INTO stop_targets (stop_item_id, target_item_id, prior_state, resulting_state)
         VALUES (?1, ?2, ?3, ?4)",
        stop,
        item,
        prior,
        result,
    )
    .execute(&mut *conn)
    .await
    .sql(SessionEntity::WorkItem)?;
    Ok(())
}

async fn apply_attempt(conn: &mut SqliteConnection, change: &AttemptChange) -> StoreResult<()> {
    const ENTITY: SessionEntity = SessionEntity::Attempt;
    match change {
        AttemptChange::Started { attempt, at } => insert_attempt(conn, attempt, *at).await,
        AttemptChange::Finished { id, at } => {
            let id = blob(id);
            let at = at.unix_millis();
            let changed = sqlx::query!(
                "UPDATE execution_attempts SET state = 'finished', finished_at = ?1
                 WHERE attempt_id = ?2 AND state = 'started'",
                at,
                id,
            )
            .execute(&mut *conn)
            .await
            .sql(ENTITY)?
            .rows_affected();
            // An event naming an unknown attempt, such as `WorkspacePrepared`, ends here.
            if changed == 1 {
                Ok(())
            } else {
                Err(corrupt(ENTITY, "unknown attempt"))
            }
        }
    }
}

async fn insert_attempt(
    conn: &mut SqliteConnection,
    attempt: &ExecutionAttempt,
    at: Timestamp,
) -> StoreResult<()> {
    let id = blob(&attempt.id);
    let item = blob(&attempt.item);
    let (action, tool) = match attempt.action {
        AttemptAction::Tool(call) => ("tool", Some(blob(&call))),
        AttemptAction::WorkspaceAction => ("workspace_action", None),
        AttemptAction::WorkspacePrepare => ("workspace_prepare", None),
    };
    let state = attempt.state.as_str();
    let at = at.unix_millis();
    sqlx::query!(
        "INSERT INTO execution_attempts (attempt_id, item_id, tool_call_id, action, state, started_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        id,
        item,
        tool,
        action,
        state,
        at,
    )
    .execute(&mut *conn)
    .await
    .sql(SessionEntity::Attempt)?;
    Ok(())
}

/// One `execution_attempts` row in state `started`.
pub(crate) struct AttemptRow {
    pub(crate) attempt_id: Vec<u8>,
    pub(crate) item_id: Vec<u8>,
    pub(crate) tool_call_id: Option<Vec<u8>>,
    pub(crate) action: String,
    pub(crate) state: String,
}

impl TryFrom<AttemptRow> for ExecutionAttempt {
    type Error = session::Error;

    fn try_from(row: AttemptRow) -> StoreResult<Self> {
        use crate::columns::{bytes_from, text_from};
        const ENTITY: SessionEntity = SessionEntity::Attempt;
        let action = match (row.action.as_str(), row.tool_call_id.as_deref()) {
            ("tool", Some(call)) => AttemptAction::Tool(bytes_from(call, ENTITY, "tool_call_id")?),
            ("workspace_action", None) => AttemptAction::WorkspaceAction,
            ("workspace_prepare", None) => AttemptAction::WorkspacePrepare,
            _ => return Err(corrupt(ENTITY, "action")),
        };
        Ok(Self {
            id: bytes_from(&row.attempt_id, ENTITY, "attempt_id")?,
            item: bytes_from(&row.item_id, ENTITY, "item_id")?,
            action,
            state: text_from(&row.state, ENTITY, "state")?,
        })
    }
}
