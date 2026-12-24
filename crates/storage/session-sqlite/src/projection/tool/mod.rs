//! Writes requested, started and completed tool call projections.
use crate::prelude::*;

use event_records::{EventSeq, ToolOrigin};
use id_base::{RuleId, ToolCallId};
use session::{ToolCallCompleted, ToolCallRecord, ToolDecision};

use crate::columns::{
    ArgsColumns, DiffColumns, blob, optional_blob, optional_int, optional_seq, seq,
    tool_status_text,
};

use super::one_row;

mod heads;
mod page;
pub(crate) mod progress;
mod read;
mod result;

pub(crate) use read::{read_running_tool_calls, read_tool_calls, select_tool_call};

const ENTITY: SessionEntity = SessionEntity::ToolCall;

fn decision_columns(decision: ToolDecision) -> (&'static str, Option<RuleId>) {
    match decision {
        ToolDecision::AutoAllowed => ("auto_allowed", None),
        ToolDecision::RuleAllowed(rule) => ("rule_allowed", Some(rule)),
        ToolDecision::NeedsApproval => ("needs_approval", None),
        ToolDecision::NotPermitted => ("not_permitted", None),
        ToolDecision::Delegated => ("delegated", None),
    }
}

/// Inserts a just requested call; the projector leaves the later columns empty.
pub(super) async fn insert(conn: &mut SqliteConnection, call: &ToolCallRecord) -> StoreResult<()> {
    let id = blob(&call.tool_call_id);
    let turn = blob(&call.turn_id);
    let round = i64::from(call.round);
    let ordinal = i64::from(call.origin.ordinal());
    let (origin, provider, parent, line_hint) = match &call.origin {
        ToolOrigin::Model {
            provider_call_id, ..
        } => ("model", Some(provider_call_id.as_str()), None, None),
        ToolOrigin::Script {
            parent, line_hint, ..
        } => ("script", None, Some(blob(parent)), line_hint.map(i64::from)),
    };
    let tool = call.tool_name.as_str();
    let effects = i64::from(call.effects.bits());
    let args = ArgsColumns::from(&call.args);
    let (decision, rule) = decision_columns(call.decision);
    let rule = optional_blob(rule.as_ref());
    let state = call.state.as_str();
    let subject = serde_base::encode(&call.subject).stored(ENTITY, "subject")?;
    let args_digest = blob(&call.args_digest);
    let args_size = crate::columns::int(call.args_size, "args_size")?;
    let environment = optional_blob(call.environment.as_ref());
    let requested = seq(call.requested_seq)?;
    let started = optional_seq(call.started_seq)?;
    sqlx::query!(
        "INSERT INTO tool_calls
           (tool_call_id, turn_id, round, origin, ordinal, provider_call_id, parent_tool_call_id, line_hint, tool_name, effects, args_inline,
            args_blob, args_preview, decision, matched_rule, state, requested_seq, started_seq, subject, args_digest, args_size, environment, args_media_type)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
        id,
        turn,
        round,
        origin,
        ordinal,
        provider,
        parent,
        line_hint,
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
        subject,
        args_digest,
        args_size,
        environment,
        args.media_type,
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
    deadline_class: event_records::ToolDeadline,
    deadline_ms: u64,
) -> StoreResult<()> {
    let id = blob(&call);
    let started = seq(started)?;
    let deadline_class = serde_base::encode(&deadline_class).stored(ENTITY, "deadline_class")?;
    let deadline_ms = crate::columns::int(deadline_ms, "deadline_ms")?;
    let changed = sqlx::query!(
        "UPDATE tool_calls SET state = 'running', started_seq = ?1, deadline_class = ?2, deadline_ms = ?3 WHERE tool_call_id = ?4 AND state = 'requested'",
        started,
        deadline_class,
        deadline_ms,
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
    let partial = event.partial_effects.as_str();
    let digest = event
        .child_digest
        .as_ref()
        .map(serde_base::encode)
        .transpose()
        .stored(ENTITY, "child_digest")?;
    let capture = event
        .capture
        .as_ref()
        .map(serde_base::encode)
        .transpose()
        .stored(ENTITY, "capture")?;
    let result::Columns {
        encoded: result,
        blob: result_blob,
    } = result::columns(event.result.as_ref())?;
    let output_media = event.output.as_ref().map(|value| value.media_type.as_str());
    let manifest_media = event
        .store_manifest
        .as_ref()
        .map(|value| value.media_type.as_str());
    let manifest = event
        .store_manifest
        .as_ref()
        .map(|value| blob(&value.digest));
    let changed = sqlx::query!(
        "UPDATE tool_calls SET state = 'completed', status = ?1, exit_code = ?2, summary = ?3,
           output_blob = ?4, output_preview = ?5, output_truncated = ?6, diff_blob = ?7,
           diff_files = ?8, diff_insertions = ?9, diff_deletions = ?10, duration_ms = ?11,
           completed_seq = ?12, partial_effects = ?13, child_digest = ?14, store_manifest = ?15, capture = ?16, output_media_type = ?17, diff_media_type = ?18, manifest_media_type = ?19,
           result = ?20, result_blob = ?21
         WHERE tool_call_id = ?22 AND state <> 'completed'",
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
        partial,
        digest,
        manifest,
        capture,
        output_media,
        diff.media_type,
        manifest_media,
        result,
        result_blob,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "tool call already completed")?;
    if let Some(manifest) = manifest {
        let turn = blob(&event.turn_id);
        let changed = sqlx::query!("UPDATE turns SET store_manifest = ?1, manifest_media_type = ?2 WHERE turn_id = ?3 AND state = 'running'", manifest, manifest_media, turn)
            .execute(&mut *conn).await.sql(ENTITY)?.rows_affected();
        one_row(changed, SessionEntity::Turn, "turn is not running")?;
    }
    super::turn::update_seen_files(conn, event.turn_id, &event.seen_files).await
}
