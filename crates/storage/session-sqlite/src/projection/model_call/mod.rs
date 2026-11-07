//! `model_calls`.
use crate::prelude::*;

use event_records::EventSeq;
use id_base::TurnId;
use session::{ModelCallCompleted, ModelCallRecord};
use work_queue::FailureClass;

use crate::columns::{
    UsageColumns, blob, bounded, bytes_from, call_status_from, call_status_text, finish_from,
    finish_text, int, int_from, optional_int, optional_int_from, optional_seq, optional_seq_from,
    optional_text_from, seq, seq_from,
};

use super::one_row;

// Model calls belong to their turn; the error vocabulary has no entity of their own.
const ENTITY: SessionEntity = SessionEntity::Turn;

struct CallRow {
    turn_id: Vec<u8>,
    round: i64,
    profile_id: Vec<u8>,
    model: String,
    status: Option<String>,
    finish_reason: Option<String>,
    error_class: Option<String>,
    usage_input: Option<i64>,
    usage_output: Option<i64>,
    usage_reasoning: Option<i64>,
    usage_cache_read: Option<i64>,
    usage_cache_write: Option<i64>,
    latency_ms: Option<i64>,
    first_event_ms: Option<i64>,
    context_bytes: i64,
    started_seq: i64,
    completed_seq: Option<i64>,
}

impl TryFrom<CallRow> for ModelCallRecord {
    type Error = session::Error;

    fn try_from(row: CallRow) -> StoreResult<Self> {
        let usage = match (
            row.usage_input,
            row.usage_output,
            row.usage_reasoning,
            row.usage_cache_read,
            row.usage_cache_write,
        ) {
            (None, None, None, None, None) => None,
            (Some(input), Some(output), Some(reasoning), Some(cache_read), Some(cache_write)) => {
                let columns = UsageColumns {
                    input,
                    output,
                    reasoning,
                    cache_read,
                    cache_write,
                };
                Some(columns.into_usage(ENTITY)?)
            }
            _ => return Err(crate::error::corrupt(ENTITY, "model call usage")),
        };
        Ok(Self {
            turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
            round: int_from(row.round, ENTITY, "round")?,
            profile_id: bytes_from(&row.profile_id, ENTITY, "profile_id")?,
            model: bounded(row.model, ENTITY, "model")?,
            status: row.status.as_deref().map(call_status_from).transpose()?,
            finish_reason: row.finish_reason.as_deref().map(finish_from).transpose()?,
            error_class: optional_text_from::<FailureClass>(
                row.error_class.as_deref(),
                ENTITY,
                "error_class",
            )?,
            usage,
            latency_ms: optional_int_from(row.latency_ms, ENTITY, "latency_ms")?,
            first_event_ms: optional_int_from(row.first_event_ms, ENTITY, "first_event_ms")?,
            context_bytes: int_from(row.context_bytes, ENTITY, "context_bytes")?,
            started_seq: seq_from(row.started_seq, ENTITY, "started_seq")?,
            completed_seq: optional_seq_from(row.completed_seq, ENTITY, "completed_seq")?,
        })
    }
}

pub(super) async fn insert(conn: &mut SqliteConnection, call: &ModelCallRecord) -> StoreResult<()> {
    let turn = blob(&call.turn_id);
    let round = i64::from(call.round);
    let profile = blob(&call.profile_id);
    let model = call.model.as_str();
    let context = int(call.context_bytes, "context_bytes")?;
    let started = seq(call.started_seq)?;
    let completed = optional_seq(call.completed_seq)?;
    let status = call.status.map(call_status_text).transpose()?;
    sqlx::query!(
        "INSERT INTO model_calls
           (turn_id, round, profile_id, model, status, context_bytes, started_seq, completed_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        turn,
        round,
        profile,
        model,
        status,
        context,
        started,
        completed,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

pub(super) async fn end(
    conn: &mut SqliteConnection,
    event: &ModelCallCompleted,
    completed: EventSeq,
) -> StoreResult<()> {
    let turn = blob(&event.turn_id);
    let round = i64::from(event.round);
    let status = call_status_text(event.status)?;
    let finish = event.finish_reason.map(finish_text).transpose()?;
    let class = event.error_class.map(FailureClass::as_str);
    let usage = UsageColumns::try_from(event.usage)?;
    let latency = int(event.latency_ms, "latency_ms")?;
    let first_event = optional_int(event.first_event_ms, "first_event_ms")?;
    let completed = seq(completed)?;
    let changed = sqlx::query!(
        "UPDATE model_calls SET status = ?1, finish_reason = ?2, error_class = ?3, usage_input = ?4,
           usage_output = ?5, usage_reasoning = ?6, usage_cache_read = ?7, usage_cache_write = ?8,
           latency_ms = ?9, first_event_ms = ?10, completed_seq = ?11
         WHERE turn_id = ?12 AND round = ?13 AND completed_seq IS NULL",
        status,
        finish,
        class,
        usage.input,
        usage.output,
        usage.reasoning,
        usage.cache_read,
        usage.cache_write,
        latency,
        first_event,
        completed,
        turn,
        round,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "model call is not open")
}

/// Reads a turn's model calls by round.
pub(crate) async fn read_model_calls(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<Vec<ModelCallRecord>> {
    let id = blob(&turn);
    let rows = sqlx::query_as!(
        CallRow,
        "SELECT turn_id, round, profile_id, model, status, finish_reason, error_class, usage_input,
                usage_output, usage_reasoning, usage_cache_read, usage_cache_write, latency_ms,
                first_event_ms, context_bytes, started_seq, completed_seq
         FROM model_calls WHERE turn_id = ?1 ORDER BY round",
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(ModelCallRecord::try_from).collect()
}
