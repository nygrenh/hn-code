//! `tool_calls`.
use crate::prelude::*;

use event_records::{EffectSet, EventSeq};
use id_base::{RuleId, ToolCallId, TurnId};
use session::{ToolCallCompleted, ToolCallRecord, ToolDecision};

use crate::{
    columns::{
        ArgsColumns, DiffColumns, JoinedBlob, args_from, blob, bounded, bytes_from, diff_from,
        flag_from, int_from, optional_blob, optional_bounded, optional_int, optional_int_from,
        optional_seq, optional_seq_from, seq, seq_from, text_from, tool_status_from,
        tool_status_text,
    },
    error::corrupt,
};

use super::one_row;

const ENTITY: SessionEntity = SessionEntity::ToolCall;

struct ToolRow {
    tool_call_id: Vec<u8>,
    turn_id: Vec<u8>,
    round: i64,
    ordinal: i64,
    provider_call_id: String,
    tool_name: String,
    effects: i64,
    args_inline: Option<String>,
    args_blob: Option<Vec<u8>>,
    args_preview: Option<String>,
    decision: String,
    matched_rule: Option<Vec<u8>>,
    state: String,
    status: Option<String>,
    exit_code: Option<i64>,
    summary: Option<String>,
    output_blob: Option<Vec<u8>>,
    output_preview: Option<String>,
    output_truncated: i64,
    diff_blob: Option<Vec<u8>>,
    diff_files: Option<i64>,
    diff_insertions: Option<i64>,
    diff_deletions: Option<i64>,
    duration_ms: Option<i64>,
    requested_seq: i64,
    started_seq: Option<i64>,
    completed_seq: Option<i64>,
    args_size: Option<i64>,
    args_media_type: Option<String>,
    output_size: Option<i64>,
    output_media_type: Option<String>,
    diff_size: Option<i64>,
    diff_media_type: Option<String>,
}

fn decision_columns(decision: ToolDecision) -> (&'static str, Option<RuleId>) {
    match decision {
        ToolDecision::AutoAllowed => ("auto_allowed", None),
        ToolDecision::RuleAllowed(rule) => ("rule_allowed", Some(rule)),
        ToolDecision::NeedsApproval => ("needs_approval", None),
        ToolDecision::NotPermitted => ("not_permitted", None),
    }
}

fn decision_from(decision: &str, rule: Option<&[u8]>) -> StoreResult<ToolDecision> {
    match (decision, rule) {
        ("auto_allowed", None) => Ok(ToolDecision::AutoAllowed),
        ("rule_allowed", Some(rule)) => Ok(ToolDecision::RuleAllowed(bytes_from(
            rule,
            ENTITY,
            "matched_rule",
        )?)),
        ("needs_approval", None) => Ok(ToolDecision::NeedsApproval),
        ("not_permitted", None) => Ok(ToolDecision::NotPermitted),
        _ => Err(corrupt(ENTITY, "decision")),
    }
}

impl TryFrom<ToolRow> for ToolCallRecord {
    type Error = session::Error;

    fn try_from(row: ToolRow) -> StoreResult<Self> {
        let args = JoinedBlob {
            digest: row.args_blob,
            size: row.args_size,
            media_type: row.args_media_type,
        };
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
            tool_call_id: bytes_from(&row.tool_call_id, ENTITY, "tool_call_id")?,
            turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
            round: int_from(row.round, ENTITY, "round")?,
            ordinal: int_from(row.ordinal, ENTITY, "ordinal")?,
            provider_call_id: bounded(row.provider_call_id, ENTITY, "provider_call_id")?,
            tool_name: bounded(row.tool_name, ENTITY, "tool_name")?,
            effects: EffectSet::from_bits(int_from(row.effects, ENTITY, "effects")?),
            args: args_from(row.args_inline, args, row.args_preview)?,
            decision: decision_from(&row.decision, row.matched_rule.as_deref())?,
            state: text_from(&row.state, ENTITY, "state")?,
            status: row.status.as_deref().map(tool_status_from).transpose()?,
            exit_code: optional_int_from(row.exit_code, ENTITY, "exit_code")?,
            summary: optional_bounded(row.summary, ENTITY, "summary")?,
            output: output.into_ref(ENTITY, "output_blob")?,
            output_preview: optional_bounded(row.output_preview, ENTITY, "output_preview")?,
            output_truncated: flag_from(row.output_truncated, ENTITY, "output_truncated")?,
            diff: diff_from(
                diff,
                row.diff_files,
                row.diff_insertions,
                row.diff_deletions,
                ENTITY,
            )?,
            duration_ms: optional_int_from(row.duration_ms, ENTITY, "duration_ms")?,
            requested_seq: seq_from(row.requested_seq, ENTITY, "requested_seq")?,
            started_seq: optional_seq_from(row.started_seq, ENTITY, "started_seq")?,
            completed_seq: optional_seq_from(row.completed_seq, ENTITY, "completed_seq")?,
        })
    }
}

/// Inserts a just requested call; the projector leaves the later columns empty.
pub(super) async fn insert(conn: &mut SqliteConnection, call: &ToolCallRecord) -> StoreResult<()> {
    let id = blob(&call.tool_call_id);
    let turn = blob(&call.turn_id);
    let round = i64::from(call.round);
    let ordinal = i64::from(call.ordinal);
    let provider = call.provider_call_id.as_str();
    let tool = call.tool_name.as_str();
    let effects = i64::from(call.effects.bits());
    let args = ArgsColumns::from(&call.args);
    let (decision, rule) = decision_columns(call.decision);
    let rule = optional_blob(rule.as_ref());
    let state = call.state.as_str();
    let requested = seq(call.requested_seq)?;
    let started = optional_seq(call.started_seq)?;
    sqlx::query!(
        "INSERT INTO tool_calls
           (tool_call_id, turn_id, round, ordinal, provider_call_id, tool_name, effects, args_inline,
            args_blob, args_preview, decision, matched_rule, state, requested_seq, started_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        id,
        turn,
        round,
        ordinal,
        provider,
        tool,
        effects,
        args.inline,
        args.blob,
        args.preview,
        decision,
        rule,
        state,
        requested,
        started,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

pub(super) async fn set_awaiting(conn: &mut SqliteConnection, call: ToolCallId) -> StoreResult<()> {
    let id = blob(&call);
    let changed = sqlx::query!(
        "UPDATE tool_calls SET state = 'awaiting_approval' WHERE tool_call_id = ?1 AND state = 'requested'",
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "tool call is not requested")
}

pub(super) async fn set_answered(conn: &mut SqliteConnection, call: ToolCallId) -> StoreResult<()> {
    let id = blob(&call);
    let changed = sqlx::query!(
        "UPDATE tool_calls SET state = 'requested' WHERE tool_call_id = ?1 AND state = 'awaiting_approval'",
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "tool call is not awaiting approval")
}

pub(super) async fn set_running(
    conn: &mut SqliteConnection,
    call: ToolCallId,
    started: EventSeq,
) -> StoreResult<()> {
    let id = blob(&call);
    let started = seq(started)?;
    let changed = sqlx::query!(
        "UPDATE tool_calls SET state = 'running', started_seq = ?1 WHERE tool_call_id = ?2 AND state = 'requested'",
        started,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "tool call is not requested")
}

pub(super) async fn end(
    conn: &mut SqliteConnection,
    event: &ToolCallCompleted,
    completed: EventSeq,
) -> StoreResult<()> {
    let id = blob(&event.tool_call_id);
    let status = tool_status_text(event.status)?;
    let exit_code = event.exit_code.map(i64::from);
    let summary = event.summary.as_str();
    let output = event.output.as_ref().map(|output| blob(&output.digest));
    let preview = event.output_preview.as_str();
    let truncated = i64::from(event.output_truncated);
    let diff = DiffColumns::from(event.diff.as_ref());
    let duration = optional_int(event.duration_ms, "duration_ms")?;
    let completed = seq(completed)?;
    let changed = sqlx::query!(
        "UPDATE tool_calls SET state = 'completed', status = ?1, exit_code = ?2, summary = ?3,
           output_blob = ?4, output_preview = ?5, output_truncated = ?6, diff_blob = ?7,
           diff_files = ?8, diff_insertions = ?9, diff_deletions = ?10, duration_ms = ?11,
           completed_seq = ?12
         WHERE tool_call_id = ?13 AND state <> 'completed'",
        status,
        exit_code,
        summary,
        output,
        preview,
        truncated,
        diff.blob,
        diff.files,
        diff.insertions,
        diff.deletions,
        duration,
        completed,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "tool call already completed")
}

/// Reads a turn's tool calls by round and ordinal.
pub(crate) async fn read_tool_calls(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<Vec<ToolCallRecord>> {
    let id = blob(&turn);
    let rows = sqlx::query_as!(
        ToolRow,
        r#"SELECT t.tool_call_id, t.turn_id, t.round, t.ordinal, t.provider_call_id, t.tool_name,
                  t.effects, t.args_inline, t.args_blob, t.args_preview, t.decision, t.matched_rule,
                  t.state, t.status, t.exit_code, t.summary, t.output_blob, t.output_preview,
                  t.output_truncated, t.diff_blob, t.diff_files, t.diff_insertions, t.diff_deletions,
                  t.duration_ms, t.requested_seq, t.started_seq, t.completed_seq,
                  a.size AS "args_size?", a.media_type AS "args_media_type?",
                  o.size AS "output_size?", o.media_type AS "output_media_type?",
                  d.size AS "diff_size?", d.media_type AS "diff_media_type?"
           FROM tool_calls t
           LEFT JOIN blobs a ON a.digest = t.args_blob
           LEFT JOIN blobs o ON o.digest = t.output_blob
           LEFT JOIN blobs d ON d.digest = t.diff_blob
           WHERE t.turn_id = ?1 ORDER BY t.round, t.ordinal"#,
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(ToolCallRecord::try_from).collect()
}
