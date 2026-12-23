//! `workspace_actions`.
use crate::prelude::*;

use event_records::EventSeq;
use session::{WorkspaceActionEnd, WorkspaceActionFinished, WorkspaceActionRecord};
use work_queue::{Effects, FailureClass};

use crate::{
    columns::{
        JoinedBlob, blob, bytes_from, int, optional_bounded, optional_int_from, optional_seq_from,
        seq, seq_from, text_from,
    },
    error::corrupt,
};

use super::one_row;

const ENTITY: SessionEntity = SessionEntity::Workspace;

struct ActionRow {
    item_id: Vec<u8>,
    attempt_id: Vec<u8>,
    outcome: Option<String>,
    failure_class: Option<String>,
    interrupted_effects: Option<String>,
    exit_code: Option<i64>,
    output_blob: Option<Vec<u8>>,
    output_preview: Option<String>,
    duration_ms: Option<i64>,
    started_seq: i64,
    finished_seq: Option<i64>,
    output_size: Option<i64>,
    output_media_type: Option<String>,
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
        Ok(Self {
            item_id: bytes_from(&row.item_id, ENTITY, "item_id")?,
            attempt_id: bytes_from(&row.attempt_id, ENTITY, "attempt_id")?,
            end: end_from(
                row.outcome.as_deref(),
                row.failure_class.as_deref(),
                row.interrupted_effects.as_deref(),
            )?,
            exit_code: optional_int_from(row.exit_code, ENTITY, "exit_code")?,
            output: output.into_ref(ENTITY, "output_blob")?,
            output_preview: optional_bounded(row.output_preview, ENTITY, "output_preview")?,
            duration_ms: optional_int_from(row.duration_ms, ENTITY, "duration_ms")?,
            started_seq: seq_from(row.started_seq, ENTITY, "started_seq")?,
            finished_seq: optional_seq_from(row.finished_seq, ENTITY, "finished_seq")?,
        })
    }
}

pub(super) async fn insert_action(
    conn: &mut SqliteConnection,
    action: &WorkspaceActionRecord,
) -> StoreResult<()> {
    let item = blob(&action.item_id);
    let attempt = blob(&action.attempt_id);
    let started = seq(action.started_seq)?;
    sqlx::query!(
        "INSERT INTO workspace_actions (item_id, attempt_id, started_seq)
         VALUES (?1, ?2, ?3)",
        item,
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
    let output = event.output.as_ref().map(|output| blob(&output.digest));
    let output_media = event.output.as_ref().map(|value| value.media_type.as_str());
    let preview = event.output_preview.as_str();
    let duration = int(event.duration_ms, "duration_ms")?;
    let finished = seq(finished)?;
    let changed = sqlx::query!(
        "UPDATE workspace_actions SET outcome = ?1, failure_class = ?2, interrupted_effects = ?3,
           exit_code = ?4, output_blob = ?5, output_preview = ?6, duration_ms = ?7,
           finished_seq = ?8, output_media_type = ?9
         WHERE item_id = ?10 AND finished_seq IS NULL",
        outcome,
        class,
        effects,
        exit_code,
        output,
        preview,
        duration,
        finished,
        output_media,
        item,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "workspace action is not open")
}

/// Reads the actions not finished, by item.
pub(crate) async fn read_open_actions(
    conn: &mut SqliteConnection,
) -> StoreResult<Vec<WorkspaceActionRecord>> {
    let rows = sqlx::query_as!(
        ActionRow,
        r#"SELECT w.item_id, w.attempt_id, w.outcome, w.failure_class,
                  w.interrupted_effects, w.exit_code, w.output_blob, w.output_preview,
                  w.duration_ms, w.started_seq, w.finished_seq,
                  o.size AS "output_size?", w.output_media_type AS "output_media_type?"
           FROM workspace_actions w
           LEFT JOIN blobs o ON o.digest = w.output_blob
           WHERE w.finished_seq IS NULL ORDER BY w.item_id"#
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter()
        .map(WorkspaceActionRecord::try_from)
        .collect()
}
