//! `context_summaries`.
use crate::prelude::*;

use event_records::{BoundedText, EventSeq, Usage};
use id_base::{ContextRootId, ItemId, SummaryId, TurnId};
use session::{
    FailedAttempt, OpenSummary, RootPlace, SummaryCause, SummaryEnd, SummaryFailure, SummaryMethod,
    SummaryRecord,
};
use work_queue::SummaryFocus;

use crate::{
    columns::{
        UsageColumns, blob, bounded, bytes_from, int, int_from, optional_blob, optional_bytes_from,
        optional_int_from, seq,
    },
    error::corrupt,
};

use super::one_row;

const ENTITY: SessionEntity = SessionEntity::ContextSummary;

const fn method_text(method: SummaryMethod) -> &'static str {
    match method {
        SummaryMethod::Whole => "whole",
        SummaryMethod::ToAnchor => "to_anchor",
        SummaryMethod::Transcript => "transcript",
    }
}

const fn failure_text(failure: SummaryFailure) -> &'static str {
    match failure {
        SummaryFailure::Model(class) => class.as_str(),
        SummaryFailure::UnusableAnswer => "unusable_answer",
        SummaryFailure::NotSmaller => "not_smaller",
        SummaryFailure::TooLong => "too_long",
        SummaryFailure::Stopped => "stopped",
        SummaryFailure::Interrupted => "interrupted",
    }
}

/// The newest automatic run in `turn` since `root` was made, unless it wrote its summary or
/// was cut off from outside.
pub(crate) async fn read_failed_attempt(
    conn: &mut SqliteConnection,
    turn: TurnId,
    root: Option<ContextRootId>,
) -> StoreResult<Option<FailedAttempt>> {
    let id = blob(&turn);
    let root = optional_blob(root.as_ref());
    let row = sqlx::query!(
        "SELECT profile_id, model, tokens_before FROM context_summaries
         WHERE at_turn_id = ?1 AND state = 'failed' AND cause <> 'command'
           AND failure NOT IN ('stopped', 'interrupted')
           AND started_seq > COALESCE((SELECT created_seq FROM context_roots WHERE root_id = ?2), 0)
         ORDER BY started_seq DESC LIMIT 1",
        id,
        root,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    row.map(|row| {
        Ok(FailedAttempt {
            profile_id: bytes_from(&row.profile_id, ENTITY, "profile_id")?,
            model: bounded(row.model, ENTITY, "model")?,
            tokens: int_from(row.tokens_before, ENTITY, "tokens_before")?,
        })
    })
    .transpose()
}

pub(super) async fn insert(conn: &mut SqliteConnection, record: &SummaryRecord) -> StoreResult<()> {
    let event = &record.event;
    let id = blob(&event.summary_id);
    let item = blob(&event.item_id);
    let at = blob(&event.place.turn());
    let before = event.place.before_round().map(|it| i64::from(it.get()));
    let (cause, focus) = match &event.cause {
        SummaryCause::Automatic => ("automatic", None),
        SummaryCause::Overflow => ("overflow", None),
        SummaryCause::Command { focus } => ("command", focus.as_ref()),
    };
    let focus = focus.map(SummaryFocus::as_str);
    let choice = optional_blob(event.choice_id.as_ref());
    let version = i64::from(event.prompt_version.get());
    let profile = blob(&event.writer.profile_id);
    let provider = event.writer.provider_kind.as_str();
    let model = event.writer.model.as_str();
    let tokens = int(event.tokens_before, "tokens_before")?;
    let started = seq(record.started_seq)?;
    sqlx::query!(
        "INSERT INTO context_summaries
           (summary_id, item_id, at_turn_id, before_round, cause, focus, choice_id, prompt_version,
            profile_id, provider_kind, model, tokens_before, state, started_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'running', ?13)",
        id,
        item,
        at,
        before,
        cause,
        focus,
        choice,
        version,
        profile,
        provider,
        model,
        tokens,
        started,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// The columns an end fills, whichever it is.
struct EndColumns<'a> {
    state: &'static str,
    failure: Option<&'static str>,
    message: Option<&'a str>,
    method: Option<&'static str>,
    requests: u16,
    usage: Usage,
    served_model: Option<&'a str>,
    served_provider: Option<&'a str>,
    latency_ms: u64,
}

impl<'a> From<&'a SummaryEnd> for EndColumns<'a> {
    fn from(end: &'a SummaryEnd) -> Self {
        match end {
            SummaryEnd::Completed(run) => Self {
                state: "completed",
                failure: None,
                message: None,
                method: Some(method_text(run.method)),
                requests: run.requests,
                usage: run.usage,
                served_model: run.served_model.as_ref().map(BoundedText::as_str),
                served_provider: run.served_provider.as_ref().map(BoundedText::as_str),
                latency_ms: run.latency_ms,
            },
            SummaryEnd::Failed(event) => Self {
                state: "failed",
                failure: Some(failure_text(event.failure)),
                message: event.message.as_ref().map(BoundedText::as_str),
                method: event.method.map(method_text),
                requests: event.requests,
                usage: event.usage,
                served_model: None,
                served_provider: None,
                latency_ms: event.latency_ms,
            },
        }
    }
}

pub(super) async fn end(
    conn: &mut SqliteConnection,
    summary: SummaryId,
    end: &SummaryEnd,
    ended: EventSeq,
) -> StoreResult<()> {
    let id = blob(&summary);
    let columns = EndColumns::from(end);
    let usage = UsageColumns::try_from(columns.usage)?;
    let requests = i64::from(columns.requests);
    let latency = int(columns.latency_ms, "latency_ms")?;
    let ended = seq(ended)?;
    let changed = sqlx::query!(
        "UPDATE context_summaries SET state = ?2, failure = ?3, failure_message = ?4, method = ?5,
           requests = ?6, usage_input = ?7, usage_output = ?8, usage_reasoning = ?9,
           usage_cache_read = ?10, usage_cache_write = ?11, usage_cost = ?12,
           usage_upstream_cost = ?13, served_model = ?14, served_provider = ?15,
           latency_ms = ?16, ended_seq = ?17
         WHERE summary_id = ?1 AND state = 'running'",
        id,
        columns.state,
        columns.failure,
        columns.message,
        columns.method,
        requests,
        usage.input,
        usage.output,
        usage.reasoning,
        usage.cache_read,
        usage.cache_write,
        usage.cost,
        usage.upstream_cost,
        columns.served_model,
        columns.served_provider,
        latency,
        ended,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    one_row(changed, ENTITY, "running")
}

/// Reads the run that has not ended.
pub(crate) async fn read_open_summary(
    conn: &mut SqliteConnection,
) -> StoreResult<Option<OpenSummary>> {
    let row = sqlx::query!(
        "SELECT summary_id, item_id, at_turn_id, before_round, choice_id
         FROM context_summaries WHERE state = 'running'"
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let turn: TurnId = bytes_from(&row.at_turn_id, ENTITY, "at_turn_id")?;
    let round = optional_int_from::<u32>(row.before_round, ENTITY, "before_round")?;
    let item_id: ItemId = bytes_from(&row.item_id, ENTITY, "item_id")?;
    Ok(Some(OpenSummary {
        summary_id: bytes_from(&row.summary_id, ENTITY, "summary_id")?,
        item_id,
        place: match round {
            None => RootPlace::AfterTurn(turn),
            Some(round) => RootPlace::BeforeRound {
                turn,
                round: std::num::NonZeroU32::new(round)
                    .ok_or_else(|| corrupt(ENTITY, "before_round"))?,
            },
        },
        choice: optional_bytes_from(row.choice_id.as_deref(), ENTITY, "choice_id")?,
    }))
}
