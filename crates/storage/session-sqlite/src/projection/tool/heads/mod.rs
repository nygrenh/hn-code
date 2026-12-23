//! Finds the calls of a branch without reading their data.
use crate::prelude::*;

use event_records::{ResultContent, ToolCapture, ToolResult, ToolSubject};
use id_base::{ToolCallId, TurnId};
use session::{CallFilter, CallHead, subject_text};
use work_queue::Effects;

use crate::{
    SqliteSessionDb,
    columns::{
        blob, bounded, bytes_from, int_from, optional_blob, optional_bytes_from, optional_int_from,
        optional_time_from, text_from, tool_status_from,
    },
};

use super::ENTITY;

/// Subjects held at once while calls are passed over.
const BATCH: i64 = 256;

struct Candidate {
    tool_call_id: Vec<u8>,
    subject: Vec<u8>,
    requested_seq: i64,
}

struct HeadRow {
    turn_id: Vec<u8>,
    parent_tool_call_id: Option<Vec<u8>>,
    tool_name: String,
    state: String,
    status: Option<String>,
    started_seq: Option<i64>,
    exit_code: Option<i64>,
    partial_effects: String,
    capture: Option<Vec<u8>>,
    result: Option<Vec<u8>>,
    ended_at: Option<i64>,
    changes: i64,
}

impl SqliteSessionDb {
    pub(crate) async fn read_branch_calls(
        &self,
        leaf: TurnId,
        filter: CallFilter,
        limit: u32,
    ) -> StoreResult<Vec<CallHead>> {
        let limit = limit as usize;
        let mut tx = self.begin_read().await?;
        let mut heads = Vec::new();
        let mut before = i64::MAX;
        loop {
            let batch = candidates(&mut tx, leaf, &filter, before).await?;
            let Some(last) = batch.last() else {
                return Ok(heads);
            };
            before = last.requested_seq;
            for call in batch {
                let subject: ToolSubject =
                    serde_base::decode_strict(&call.subject).stored(ENTITY, "subject")?;
                let wanted = filter
                    .contains
                    .as_ref()
                    .is_none_or(|text| subject_text(&subject).contains(text.as_str()));
                if !wanted {
                    continue;
                }
                if heads.len() == limit {
                    return Ok(heads);
                }
                heads.push(head(&mut tx, &call.tool_call_id, subject).await?);
            }
        }
    }
}

async fn candidates(
    conn: &mut SqliteConnection,
    leaf: TurnId,
    filter: &CallFilter,
    before: i64,
) -> StoreResult<Vec<Candidate>> {
    let leaf = blob(&leaf);
    let (first, last) = filter.ids.map_or((None, None), |(first, last)| {
        (Some(blob(&first)), Some(blob(&last)))
    });
    let turn = optional_blob(filter.turn.as_ref());
    let parent = optional_blob(filter.parent.as_ref());
    let except = optional_blob(filter.except.as_ref());
    let tool = filter.tool.as_deref();
    let any_origin = filter.ids.is_some() || tool.is_some();
    sqlx::query_as!(
        Candidate,
        r#"WITH RECURSIVE branch(turn_id, parent_turn_id) AS (
             SELECT turn_id, parent_turn_id FROM turns WHERE turn_id = ?1
             UNION ALL
             SELECT t.turn_id, t.parent_turn_id FROM turns t JOIN branch b ON t.turn_id = b.parent_turn_id
           )
           SELECT c.tool_call_id AS "tool_call_id!: Vec<u8>", c.subject AS "subject!: Vec<u8>", c.requested_seq AS "requested_seq!: i64"
           FROM tool_calls c
           WHERE c.turn_id IN (SELECT turn_id FROM branch)
             AND c.requested_seq < ?2
             AND (?3 IS NULL OR c.tool_call_id BETWEEN ?3 AND ?4)
             AND (?5 IS NULL OR c.turn_id = ?5)
             AND (?6 IS NULL OR c.parent_tool_call_id = ?6)
             AND (?7 IS NULL OR c.tool_name = ?7)
             AND (?8 IS NULL OR (c.tool_call_id <> ?8 AND c.parent_tool_call_id IS NOT ?8))
             AND (?9 OR c.origin = 'script')
           ORDER BY c.requested_seq DESC LIMIT ?10"#,
        leaf,
        before,
        first,
        last,
        turn,
        parent,
        tool,
        except,
        any_origin,
        BATCH,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)
}

async fn head(
    conn: &mut SqliteConnection,
    id: &[u8],
    subject: ToolSubject,
) -> StoreResult<CallHead> {
    let row = sqlx::query_as!(
        HeadRow,
        r#"SELECT c.turn_id, c.parent_tool_call_id, c.tool_name, c.state, c.status, c.started_seq, c.exit_code,
                  c.partial_effects, c.capture, c.result, e.occurred_at AS "ended_at?: i64",
                  (SELECT count(*) FROM tool_calls o
                   WHERE o.started_seq IS NOT NULL AND (o.effects & ~33) <> 0
                     AND (o.completed_seq IS NULL OR o.completed_seq > c.completed_seq))
                  + (SELECT count(*) FROM workspace_actions w
                     WHERE w.finished_seq IS NULL OR w.finished_seq > c.completed_seq) AS "changes!: i64"
           FROM tool_calls c LEFT JOIN events e ON e.seq = c.completed_seq
           WHERE c.tool_call_id = ?1"#,
        id,
    )
    .fetch_one(&mut *conn)
    .await
    .sql(ENTITY)?;
    let capture: Option<ToolCapture> = row
        .capture
        .as_deref()
        .map(serde_base::decode_strict)
        .transpose()
        .stored(ENTITY, "capture")?;
    Ok(CallHead {
        tool_call_id: bytes_from::<ToolCallId>(id, ENTITY, "tool_call_id")?,
        turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
        parent: optional_bytes_from(
            row.parent_tool_call_id.as_deref(),
            ENTITY,
            "parent_tool_call_id",
        )?,
        tool_name: bounded(row.tool_name, ENTITY, "tool_name")?,
        subject,
        state: text_from(&row.state, ENTITY, "state")?,
        status: row.status.as_deref().map(tool_status_from).transpose()?,
        started: row.started_seq.is_some(),
        exit_code: optional_int_from(row.exit_code, ENTITY, "exit_code")?,
        partial_effects: text_from::<Effects>(&row.partial_effects, ENTITY, "partial_effects")?,
        kept_bytes: kept_bytes(capture.as_ref(), row.result.as_deref())?,
        ended_at: optional_time_from(row.ended_at, ENTITY, "occurred_at")?,
        changes_since: int_from(row.changes, ENTITY, "changes")?,
    })
}

/// The size of the text, or of the typed fields when there is none.
fn kept_bytes(capture: Option<&ToolCapture>, result: Option<&[u8]>) -> StoreResult<u64> {
    if let Some(capture) = capture.filter(|capture| capture.retained_bytes > 0) {
        return Ok(capture.retained_bytes);
    }
    let Some(encoded) = result else {
        return Ok(0);
    };
    let result: ToolResult = serde_base::decode_strict(encoded).stored(ENTITY, "result")?;
    Ok(match result.fields {
        ResultContent::Blob(blob) => blob.size,
        ResultContent::Inline(_) => encoded.len() as u64,
    })
}
