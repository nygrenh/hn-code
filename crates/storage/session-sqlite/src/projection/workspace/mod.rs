//! `workspace` and `workspace_actions`.
use crate::prelude::*;

use event_records::{EventSeq, GitRev};
use session::{
    WorkspaceActionEnd, WorkspaceActionFinished, WorkspaceActionRecord, WorkspaceRecord,
};
use work_queue::{Effects, FailureClass};

use crate::{
    columns::{
        DiffColumns, JoinedBlob, action_from, action_text, blob, bounded, bytes_from, diff_from,
        int, optional_bounded, optional_int_from, optional_rev, optional_seq_from, seq, seq_from,
        text_from,
    },
    error::corrupt,
};

use super::one_row;

const ENTITY: SessionEntity = SessionEntity::Workspace;

struct ActionRow {
    item_id: Vec<u8>,
    action: String,
    attempt_id: Vec<u8>,
    outcome: Option<String>,
    failure_class: Option<String>,
    interrupted_effects: Option<String>,
    exit_code: Option<i64>,
    revision_before: Option<String>,
    revision_after: Option<String>,
    output_blob: Option<Vec<u8>>,
    output_preview: Option<String>,
    diff_blob: Option<Vec<u8>>,
    diff_files: Option<i64>,
    diff_insertions: Option<i64>,
    diff_deletions: Option<i64>,
    duration_ms: Option<i64>,
    started_seq: i64,
    finished_seq: Option<i64>,
    output_size: Option<i64>,
    output_media_type: Option<String>,
    diff_size: Option<i64>,
    diff_media_type: Option<String>,
}

fn end_columns(
    end: WorkspaceActionEnd,
) -> (&'static str, Option<&'static str>, Option<&'static str>) {
    match end {
        WorkspaceActionEnd::Succeeded => ("succeeded", None, None),
        WorkspaceActionEnd::Failed { class } => ("failed", Some(class.as_str()), None),
        WorkspaceActionEnd::Stopped => ("stopped", None, None),
        WorkspaceActionEnd::Interrupted { effects } => {
            ("interrupted", None, Some(effects.as_str()))
        }
    }
}

fn end_from(
    outcome: Option<&str>,
    class: Option<&str>,
    effects: Option<&str>,
) -> StoreResult<Option<WorkspaceActionEnd>> {
    match (outcome, class, effects) {
        (None, None, None) => Ok(None),
        (Some("succeeded"), None, None) => Ok(Some(WorkspaceActionEnd::Succeeded)),
        (Some("stopped"), None, None) => Ok(Some(WorkspaceActionEnd::Stopped)),
        (Some("failed"), Some(class), None) => Ok(Some(WorkspaceActionEnd::Failed {
            class: text_from::<FailureClass>(class, ENTITY, "failure_class")?,
        })),
        (Some("interrupted"), None, Some(effects)) => Ok(Some(WorkspaceActionEnd::Interrupted {
            effects: text_from::<Effects>(effects, ENTITY, "interrupted_effects")?,
        })),
        _ => Err(corrupt(ENTITY, "outcome")),
    }
}

impl TryFrom<ActionRow> for WorkspaceActionRecord {
    type Error = session::Error;

    fn try_from(row: ActionRow) -> StoreResult<Self> {
        let output = JoinedBlob {
            digest: row.output_blob,
            size: row.output_size,
            media_type: row.output_media_type,
        };
        let diff = JoinedBlob {
            digest: row.diff_blob,
            size: row.diff_size,
            media_type: row.diff_media_type,
        };
        Ok(Self {
            item_id: bytes_from(&row.item_id, ENTITY, "item_id")?,
            action: action_from(&row.action)?,
            attempt_id: bytes_from(&row.attempt_id, ENTITY, "attempt_id")?,
            end: end_from(
                row.outcome.as_deref(),
                row.failure_class.as_deref(),
                row.interrupted_effects.as_deref(),
            )?,
            exit_code: optional_int_from(row.exit_code, ENTITY, "exit_code")?,
            revision_before: optional_rev(row.revision_before, ENTITY, "revision_before")?,
            revision_after: optional_rev(row.revision_after, ENTITY, "revision_after")?,
            output: output.into_ref(ENTITY, "output_blob")?,
            output_preview: optional_bounded(row.output_preview, ENTITY, "output_preview")?,
            diff: diff_from(
                diff,
                row.diff_files,
                row.diff_insertions,
                row.diff_deletions,
                ENTITY,
            )?,
            duration_ms: optional_int_from(row.duration_ms, ENTITY, "duration_ms")?,
            started_seq: seq_from(row.started_seq, ENTITY, "started_seq")?,
            finished_seq: optional_seq_from(row.finished_seq, ENTITY, "finished_seq")?,
        })
    }
}

/// Inserts the absent `workspace` row of a new session.
pub(crate) async fn insert_absent_workspace(conn: &mut SqliteConnection) -> StoreResult<()> {
    sqlx::query!("INSERT INTO workspace (singleton, state) VALUES (1, 'absent')")
        .execute(&mut *conn)
        .await
        .sql(ENTITY)?;
    Ok(())
}

pub(super) async fn prepare(
    conn: &mut SqliteConnection,
    record: &WorkspaceRecord,
) -> StoreResult<()> {
    let branch = record.branch.as_str();
    let base = record.base_revision.as_str();
    let head = record.head_revision.as_ref().map(GitRev::as_str);
    let prepared = seq(record.prepared_seq)?;
    let changed = sqlx::query!(
        "UPDATE workspace SET state = 'prepared', branch = ?1, base_revision = ?2,
           head_revision = ?3, prepared_seq = ?4
         WHERE state = 'absent'",
        branch,
        base,
        head,
        prepared,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "workspace is already prepared")
}

pub(super) async fn set_head(conn: &mut SqliteConnection, head: &GitRev) -> StoreResult<()> {
    let head = head.as_str();
    let changed = sqlx::query!(
        "UPDATE workspace SET head_revision = ?1 WHERE state = 'prepared'",
        head,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "workspace is not prepared")
}

pub(super) async fn insert_action(
    conn: &mut SqliteConnection,
    action: &WorkspaceActionRecord,
) -> StoreResult<()> {
    let item = blob(&action.item_id);
    let text = action_text(action.action)?;
    let attempt = blob(&action.attempt_id);
    let started = seq(action.started_seq)?;
    sqlx::query!(
        "INSERT INTO workspace_actions (item_id, action, attempt_id, started_seq)
         VALUES (?1, ?2, ?3, ?4)",
        item,
        text,
        attempt,
        started,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

pub(super) async fn end_action(
    conn: &mut SqliteConnection,
    event: &WorkspaceActionFinished,
    finished: EventSeq,
) -> StoreResult<()> {
    let item = blob(&event.item_id);
    let (outcome, class, effects) = end_columns(event.end);
    let exit_code = event.exit_code.map(i64::from);
    let before = event.revision_before.as_ref().map(GitRev::as_str);
    let after = event.revision_after.as_ref().map(GitRev::as_str);
    let output = event.output.as_ref().map(|output| blob(&output.digest));
    let preview = event.output_preview.as_str();
    let diff = DiffColumns::from(event.diff.as_ref());
    let duration = int(event.duration_ms, "duration_ms")?;
    let finished = seq(finished)?;
    let changed = sqlx::query!(
        "UPDATE workspace_actions SET outcome = ?1, failure_class = ?2, interrupted_effects = ?3,
           exit_code = ?4, revision_before = ?5, revision_after = ?6, output_blob = ?7,
           output_preview = ?8, diff_blob = ?9, diff_files = ?10, diff_insertions = ?11,
           diff_deletions = ?12, duration_ms = ?13, finished_seq = ?14
         WHERE item_id = ?15 AND finished_seq IS NULL",
        outcome,
        class,
        effects,
        exit_code,
        before,
        after,
        output,
        preview,
        diff.blob,
        diff.files,
        diff.insertions,
        diff.deletions,
        duration,
        finished,
        item,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "workspace action is not open")
}

/// Reads the `workspace` row when prepared.
pub(crate) async fn read_workspace(
    conn: &mut SqliteConnection,
) -> StoreResult<Option<WorkspaceRecord>> {
    let row = sqlx::query!(
        "SELECT state, branch, base_revision, head_revision, prepared_seq FROM workspace"
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(|| corrupt(ENTITY, "workspace"))?;
    match (
        row.state.as_str(),
        row.branch,
        row.base_revision,
        row.prepared_seq,
    ) {
        ("absent", ..) => Ok(None),
        ("prepared", Some(branch), Some(base), Some(prepared)) => Ok(Some(WorkspaceRecord {
            branch: bounded(branch, ENTITY, "branch")?,
            base_revision: GitRev::new(base).stored(ENTITY, "base_revision")?,
            head_revision: optional_rev(row.head_revision, ENTITY, "head_revision")?,
            prepared_seq: seq_from(prepared, ENTITY, "prepared_seq")?,
        })),
        _ => Err(corrupt(ENTITY, "state")),
    }
}

/// Reads the actions not finished, by item.
pub(crate) async fn read_open_actions(
    conn: &mut SqliteConnection,
) -> StoreResult<Vec<WorkspaceActionRecord>> {
    let rows = sqlx::query_as!(
        ActionRow,
        r#"SELECT w.item_id, w.action, w.attempt_id, w.outcome, w.failure_class,
                  w.interrupted_effects, w.exit_code, w.revision_before, w.revision_after,
                  w.output_blob, w.output_preview, w.diff_blob, w.diff_files, w.diff_insertions,
                  w.diff_deletions, w.duration_ms, w.started_seq, w.finished_seq,
                  o.size AS "output_size?", o.media_type AS "output_media_type?",
                  d.size AS "diff_size?", d.media_type AS "diff_media_type?"
           FROM workspace_actions w
           LEFT JOIN blobs o ON o.digest = w.output_blob
           LEFT JOIN blobs d ON d.digest = w.diff_blob
           WHERE w.finished_seq IS NULL ORDER BY w.item_id"#
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter()
        .map(WorkspaceActionRecord::try_from)
        .collect()
}
