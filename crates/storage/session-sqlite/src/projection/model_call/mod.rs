//! `model_calls`.
use crate::prelude::*;

use event_records::{EventSeq, RoundAdmission, RoundCutoff};
use id_base::TurnId;
use session::{ModelCallCompleted, ModelCallRecord, RoundAdmissionClosed};
use work_queue::FailureClass;

use crate::columns::{
    JoinedBlob, ReplayColumns, UsageColumns, blob, bounded, bytes_from, call_status_from,
    call_status_text, finish_from, finish_text, int, int_from, optional_blob, optional_bounded,
    optional_bytes_from, optional_int, optional_int_from, optional_seq, optional_seq_from,
    optional_text_from, replay_from, seq, seq_from,
};

use super::one_row;

// Model calls belong to their turn; the error vocabulary has no entity of their own.
const ENTITY: SessionEntity = SessionEntity::Turn;

struct CallRow {
    turn_id: Vec<u8>,
    round: i64,
    profile_id: Vec<u8>,
    model: String,
    context_root_id: Option<Vec<u8>>,
    status: Option<String>,
    finish_reason: Option<String>,
    error_class: Option<String>,
    usage_input: Option<i64>,
    usage_output: Option<i64>,
    usage_reasoning: Option<i64>,
    usage_cache_read: Option<i64>,
    usage_cache_write: Option<i64>,
    usage_cost: Option<i64>,
    usage_upstream_cost: Option<i64>,
    latency_ms: Option<i64>,
    first_event_ms: Option<i64>,
    served_model: Option<String>,
    served_provider: Option<String>,
    replay_format: Option<String>,
    replay_inline: Option<String>,
    replay_blob: Option<Vec<u8>>,
    replay_blob_size: Option<i64>,
    replay_blob_media_type: Option<String>,
    context_bytes: i64,
    started_seq: i64,
    completed_seq: Option<i64>,
    intent_count: Option<i64>,
    admitted: Option<i64>,
    cutoff: Option<String>,
    admission_seq: Option<i64>,
}

fn cutoff_text(cutoff: RoundCutoff) -> &'static str {
    match cutoff {
        RoundCutoff::Stop => "stop",
        RoundCutoff::Steer => "steer",
        RoundCutoff::PermissionDenied => "permission_denied",
        RoundCutoff::Failure => "failure",
        RoundCutoff::Interrupted => "interrupted",
        RoundCutoff::Budget => "budget",
    }
}

fn cutoff_from(cutoff: &str) -> StoreResult<RoundCutoff> {
    match cutoff {
        "stop" => Ok(RoundCutoff::Stop),
        "steer" => Ok(RoundCutoff::Steer),
        "permission_denied" => Ok(RoundCutoff::PermissionDenied),
        "failure" => Ok(RoundCutoff::Failure),
        "interrupted" => Ok(RoundCutoff::Interrupted),
        "budget" => Ok(RoundCutoff::Budget),
        _ => Err(crate::error::corrupt(ENTITY, "round_cutoff")),
    }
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
                    cost: row.usage_cost,
                    upstream_cost: row.usage_upstream_cost,
                };
                Some(columns.into_usage(ENTITY)?)
            }
            _ => return Err(crate::error::corrupt(ENTITY, "model call usage")),
        };
        if usage.is_none() && (row.usage_cost.is_some() || row.usage_upstream_cost.is_some()) {
            return Err(crate::error::corrupt(ENTITY, "model call usage"));
        }
        let joined = JoinedBlob {
            digest: row.replay_blob,
            size: row.replay_blob_size,
            media_type: row.replay_blob_media_type,
        };
        Ok(Self {
            turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
            round: int_from(row.round, ENTITY, "round")?,
            profile_id: bytes_from(&row.profile_id, ENTITY, "profile_id")?,
            model: bounded(row.model, ENTITY, "model")?,
            context_root_id: optional_bytes_from(
                row.context_root_id.as_deref(),
                ENTITY,
                "context_root_id",
            )?,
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
            served_model: optional_bounded(row.served_model, ENTITY, "served_model")?,
            served_provider: optional_bounded(row.served_provider, ENTITY, "served_provider")?,
            replay: replay_from(row.replay_format, row.replay_inline, joined, ENTITY)?,
            context_bytes: int_from(row.context_bytes, ENTITY, "context_bytes")?,
            started_seq: seq_from(row.started_seq, ENTITY, "started_seq")?,
            completed_seq: optional_seq_from(row.completed_seq, ENTITY, "completed_seq")?,
            intent_count: optional_int_from(row.intent_count, ENTITY, "intent_count")?,
            admission_closed_seq: optional_seq_from(row.admission_seq, ENTITY, "admission_seq")?,
            admission: row
                .admitted
                .map(|admitted| {
                    Ok(RoundAdmission {
                        admitted: int_from(admitted, ENTITY, "admitted")?,
                        cutoff: row.cutoff.as_deref().map(cutoff_from).transpose()?,
                    })
                })
                .transpose()?,
        })
    }
}

pub(super) async fn insert(conn: &mut SqliteConnection, call: &ModelCallRecord) -> StoreResult<()> {
    let turn = blob(&call.turn_id);
    let round = i64::from(call.round);
    let profile = blob(&call.profile_id);
    let model = call.model.as_str();
    let root = optional_blob(call.context_root_id.as_ref());
    let context = int(call.context_bytes, "context_bytes")?;
    let started = seq(call.started_seq)?;
    let completed = optional_seq(call.completed_seq)?;
    let status = call.status.map(call_status_text).transpose()?;
    sqlx::query!(
        "INSERT INTO model_calls
           (turn_id, round, profile_id, model, status, context_bytes, started_seq, completed_seq,
            context_root_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        turn,
        round,
        profile,
        model,
        status,
        context,
        started,
        completed,
        root,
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
    let served_model = event.served_model.as_ref().map(|text| text.as_str());
    let served_provider = event.served_provider.as_ref().map(|text| text.as_str());
    let replay = ReplayColumns::from(event.replay.as_ref());
    let completed = seq(completed)?;
    let intent_count = i64::from(event.intent_count);
    let changed = sqlx::query!(
        "UPDATE model_calls SET status = ?1, finish_reason = ?2, error_class = ?3, usage_input = ?4,
           usage_output = ?5, usage_reasoning = ?6, usage_cache_read = ?7, usage_cache_write = ?8,
           usage_cost = ?9, usage_upstream_cost = ?10, latency_ms = ?11, first_event_ms = ?12,
           served_model = ?13, served_provider = ?14, replay_format = ?15, replay_inline = ?16,
           replay_blob = ?17, completed_seq = ?18, replay_media_type = ?19, intent_count = ?20
         WHERE turn_id = ?21 AND round = ?22 AND completed_seq IS NULL",
        status,
        finish,
        class,
        usage.input,
        usage.output,
        usage.reasoning,
        usage.cache_read,
        usage.cache_write,
        usage.cost,
        usage.upstream_cost,
        latency,
        first_event,
        served_model,
        served_provider,
        replay.format,
        replay.inline,
        replay.blob,
        completed,
        replay.media_type,
        intent_count,
        turn,
        round,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "model call is not open")
}

pub(super) async fn close_admission(
    conn: &mut SqliteConnection,
    event: &RoundAdmissionClosed,
    closed: EventSeq,
) -> StoreResult<()> {
    let turn = blob(&event.turn_id);
    let round = i64::from(event.round);
    let admitted = i64::from(event.admission.admitted);
    let cutoff = event.admission.cutoff.map(cutoff_text);
    let closed = seq(closed)?;
    let changed = sqlx::query!("UPDATE model_calls SET admitted = ?1, cutoff = ?2, admission_seq = ?3 WHERE turn_id = ?4 AND round = ?5 AND completed_seq IS NOT NULL AND admission_seq IS NULL", admitted, cutoff, closed, turn, round)
        .execute(&mut *conn).await.sql(ENTITY)?.rows_affected();
    one_row(changed, ENTITY, "model admission is not open")
}

/// Reads a turn's model calls by round.
pub(crate) async fn read_model_calls(
    conn: &mut SqliteConnection,
    turn: TurnId,
) -> StoreResult<Vec<ModelCallRecord>> {
    let id = blob(&turn);
    let rows = sqlx::query_as!(
        CallRow,
        r#"SELECT c.turn_id, c.round, c.profile_id, c.model, c.context_root_id, c.status, c.finish_reason,
                  c.error_class, c.usage_input, c.usage_output, c.usage_reasoning,
                  c.usage_cache_read, c.usage_cache_write, c.usage_cost, c.usage_upstream_cost,
                  c.latency_ms, c.first_event_ms, c.served_model, c.served_provider,
                  c.replay_format, c.replay_inline, c.replay_blob,
                  b.size AS "replay_blob_size?", c.replay_media_type AS "replay_blob_media_type?",
                  c.context_bytes, c.started_seq, c.completed_seq, c.intent_count, c.admitted, c.cutoff, c.admission_seq
           FROM model_calls c LEFT JOIN blobs b ON b.digest = c.replay_blob
           WHERE c.turn_id = ?1 ORDER BY c.round"#,
        id,
    )
    .fetch_all(&mut *conn)
    .await
    .sql(ENTITY)?;
    rows.into_iter().map(ModelCallRecord::try_from).collect()
}
