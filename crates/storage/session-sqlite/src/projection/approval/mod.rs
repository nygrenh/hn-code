//! `approvals`.
use crate::prelude::*;

use std::collections::BTreeSet;

use event_records::{ApprovalOutcome, DiffSummary, EffectSet, EventSeq};
use id_base::ApprovalId;
use session::{
    ApprovalListFilter, ApprovalRecord, ApprovalResolution, ApprovalResolved, ConflictCurrent,
};
use work_queue::Actor;

use crate::{
    columns::{
        ActorColumns, JoinedBlob, blob, bounded, bytes_from, int_from, optional_actor_from,
        optional_blob, optional_bounded, optional_bytes_from, optional_seq, optional_seq_from,
        optional_time_from, seq, seq_from, time_from,
    },
    error::{conflict, corrupt},
};

const ENTITY: SessionEntity = SessionEntity::Approval;

struct ApprovalRow {
    approval_id: Vec<u8>,
    item_id: Vec<u8>,
    turn_id: Vec<u8>,
    tool_call_id: Vec<u8>,
    tool_name: String,
    effects: i64,
    args_digest: Vec<u8>,
    args_size: i64,
    environment: Option<Vec<u8>>,
    remember_scopes: Vec<u8>,
    args_preview: String,
    args_blob: Option<Vec<u8>>,
    state: String,
    requested_at: i64,
    timeout_at: Option<i64>,
    requested_seq: i64,
    resolved_seq: Option<i64>,
    resolved_at: Option<i64>,
    resolved_by_kind: Option<String>,
    resolved_by_device: Option<Vec<u8>>,
    deny_reason: Option<String>,
    remember_rule_id: Option<Vec<u8>>,
    blob_size: Option<i64>,
    blob_media_type: Option<String>,
    diff_blob: Option<Vec<u8>>,
    diff_summary: Option<Vec<u8>>,
    diff_size: Option<i64>,
}

/// Reads the proposed diff; its blob column must name the blob of the stored summary.
fn proposed_diff_from(
    digest: Option<&[u8]>,
    size: Option<i64>,
    summary: Option<&[u8]>,
) -> StoreResult<Option<DiffSummary>> {
    let (digest, size, summary) = match (digest, size, summary) {
        (None, None, None) => return Ok(None),
        (Some(digest), Some(size), Some(summary)) => (digest, size, summary),
        _ => return Err(corrupt(ENTITY, "diff_blob")),
    };
    let diff: DiffSummary = serde_base::decode_strict(summary).stored(ENTITY, "diff_summary")?;
    let digest = bytes_from(digest, ENTITY, "diff_blob")?;
    if (diff.blob.digest, diff.blob.size) != (digest, int_from(size, ENTITY, "diff_blob")?) {
        return Err(corrupt(ENTITY, "diff_blob"));
    }
    Ok(Some(diff))
}

fn state_text(resolution: Option<ApprovalResolution>) -> &'static str {
    match resolution {
        None => "pending",
        Some(ApprovalResolution::Approved { .. }) => "approved",
        Some(ApprovalResolution::Denied) => "denied",
        Some(ApprovalResolution::TimedOut) => "timed_out",
        Some(ApprovalResolution::CancelledByStop) => "cancelled_by_stop",
        Some(ApprovalResolution::Interrupted) => "interrupted",
    }
}

fn resolution_from(state: &str, rule: Option<&[u8]>) -> StoreResult<Option<ApprovalResolution>> {
    let remember_rule_id = optional_bytes_from(rule, ENTITY, "remember_rule_id")?;
    let resolution = match state {
        "pending" => None,
        "approved" => Some(ApprovalResolution::Approved { remember_rule_id }),
        "denied" => Some(ApprovalResolution::Denied),
        "timed_out" => Some(ApprovalResolution::TimedOut),
        "cancelled_by_stop" => Some(ApprovalResolution::CancelledByStop),
        "interrupted" => Some(ApprovalResolution::Interrupted),
        _ => return Err(corrupt(ENTITY, "state")),
    };
    Ok(resolution)
}

impl TryFrom<ApprovalRow> for ApprovalRecord {
    type Error = session::Error;

    fn try_from(row: ApprovalRow) -> StoreResult<Self> {
        let args = JoinedBlob {
            digest: row.args_blob,
            size: row.blob_size,
            media_type: row.blob_media_type,
        };
        let record = Self {
            approval_id: bytes_from(&row.approval_id, ENTITY, "approval_id")?,
            item_id: bytes_from(&row.item_id, ENTITY, "item_id")?,
            turn_id: bytes_from(&row.turn_id, ENTITY, "turn_id")?,
            tool_call_id: bytes_from(&row.tool_call_id, ENTITY, "tool_call_id")?,
            tool_name: bounded(row.tool_name, ENTITY, "tool_name")?,
            effects: EffectSet::from_bits(int_from(row.effects, ENTITY, "effects")?),
            args_digest: bytes_from(&row.args_digest, ENTITY, "args_digest")?,
            args_size: int_from(row.args_size, ENTITY, "args_size")?,
            environment: optional_bytes_from(row.environment.as_deref(), ENTITY, "environment")?,
            remember_scopes: serde_base::decode_strict(&row.remember_scopes)
                .stored(ENTITY, "remember_scopes")?,
            args_preview: bounded(row.args_preview, ENTITY, "args_preview")?,
            args: args.into_ref(ENTITY, "args_blob")?,
            resolution: resolution_from(&row.state, row.remember_rule_id.as_deref())?,
            requested_at: time_from(row.requested_at, ENTITY, "requested_at")?,
            timeout_at: optional_time_from(row.timeout_at, ENTITY, "timeout_at")?,
            proposed_diff: proposed_diff_from(
                row.diff_blob.as_deref(),
                row.diff_size,
                row.diff_summary.as_deref(),
            )?,
            requested_seq: seq_from(row.requested_seq, ENTITY, "requested_seq")?,
            resolved_seq: optional_seq_from(row.resolved_seq, ENTITY, "resolved_seq")?,
            resolved_at: optional_time_from(row.resolved_at, ENTITY, "resolved_at")?,
            resolved_by: optional_actor_from(
                row.resolved_by_kind.as_deref(),
                row.resolved_by_device.as_deref(),
                ENTITY,
                "resolved_by",
            )?,
            deny_reason: optional_bounded(row.deny_reason, ENTITY, "deny_reason")?,
        };
        let (digest, size) = record.args.as_ref().map_or_else(
            || {
                (
                    integrity_base::BlobDigest::of(record.args_preview.as_str().as_bytes()),
                    record.args_preview.len() as u64,
                )
            },
            |blob| (blob.digest, blob.size),
        );
        if (record.args_digest, record.args_size) != (digest, size) {
            return Err(corrupt(ENTITY, "args_identity"));
        }
        Ok(record)
    }
}

pub(super) async fn insert(
    conn: &mut SqliteConnection,
    approval: &ApprovalRecord,
) -> StoreResult<()> {
    let id = blob(&approval.approval_id);
    let item = blob(&approval.item_id);
    let turn = blob(&approval.turn_id);
    let call = blob(&approval.tool_call_id);
    let tool = approval.tool_name.as_str();
    let effects = i64::from(approval.effects.bits());
    let preview = approval.args_preview.as_str();
    let args = approval.args.as_ref().map(|args| blob(&args.digest));
    let args_media = approval
        .args
        .as_ref()
        .map(|value| value.media_type.as_str());
    let state = state_text(approval.resolution);
    let requested_at = approval.requested_at.unix_millis();
    let timeout_at = approval.timeout_at.map(Timestamp::unix_millis);
    let requested = seq(approval.requested_seq)?;
    let resolved = optional_seq(approval.resolved_seq)?;
    let resolved_at = approval.resolved_at.map(Timestamp::unix_millis);
    let actor = ActorColumns::from(approval.resolved_by);
    let args_digest = blob(&approval.args_digest);
    let args_size = crate::columns::int(approval.args_size, "args_size")?;
    let environment = optional_blob(approval.environment.as_ref());
    let remember_scopes =
        serde_base::encode(&approval.remember_scopes).stored(ENTITY, "remember_scopes")?;
    let diff = approval.proposed_diff.as_ref();
    let diff_blob = diff.map(|diff| blob(&diff.blob.digest));
    let diff_summary = diff
        .map(serde_base::encode)
        .transpose()
        .stored(ENTITY, "diff_summary")?;
    sqlx::query!(
        "INSERT INTO approvals
           (approval_id, item_id, turn_id, tool_call_id, tool_name, effects, args_preview, args_blob,
            state, requested_at, timeout_at, requested_seq, resolved_seq, resolved_at,
            resolved_by_kind, resolved_by_device, args_digest, args_size, environment, remember_scopes, args_media_type,
            diff_blob, diff_summary)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
        id,
        item,
        turn,
        call,
        tool,
        effects,
        preview,
        args,
        state,
        requested_at,
        timeout_at,
        requested,
        resolved,
        resolved_at,
        actor.kind,
        actor.device,
        args_digest,
        args_size,
        environment,
        remember_scopes,
        args_media,
        diff_blob,
        diff_summary,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Resolves a pending row. First writer wins: a second answer is `Conflict` with the
/// first writer's outcome.
pub(super) async fn end(
    conn: &mut SqliteConnection,
    event: &ApprovalResolved,
    resolved: EventSeq,
    at: Timestamp,
    by: Actor,
) -> StoreResult<()> {
    let id = blob(&event.approval_id);
    let state = state_text(Some(event.resolution));
    let resolved = seq(resolved)?;
    let at = at.unix_millis();
    let actor = ActorColumns::from(by);
    let reason = event.reason.as_ref().map(|reason| reason.as_str());
    let rule = match event.resolution {
        ApprovalResolution::Approved { remember_rule_id } => remember_rule_id,
        _ => None,
    };
    let rule = optional_blob(rule.as_ref());
    let changed = sqlx::query!(
        "UPDATE approvals SET state = ?1, resolved_seq = ?2, resolved_at = ?3,
           resolved_by_kind = ?4, resolved_by_device = ?5, deny_reason = ?6, remember_rule_id = ?7
         WHERE approval_id = ?8 AND state = 'pending'",
        state,
        resolved,
        at,
        actor.kind,
        actor.device,
        reason,
        rule,
        id,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?
    .rows_affected();
    if changed == 1 {
        return Ok(());
    }
    let existing = select_approval(conn, event.approval_id)
        .await?
        .and_then(|approval| approval.resolution)
        .ok_or_else(|| corrupt(ENTITY, "unknown approval"))?;
    let outcome: ApprovalOutcome = existing.outcome();
    Err(conflict(
        ENTITY,
        "state",
        ConflictCurrent::Approval(outcome),
        "approval was already resolved",
    ))
}

/// Reads one approval.
pub(crate) async fn select_approval(
    conn: &mut SqliteConnection,
    approval: ApprovalId,
) -> StoreResult<Option<ApprovalRecord>> {
    let id = blob(&approval);
    let row = sqlx::query_as!(
        ApprovalRow,
        r#"SELECT p.approval_id, p.item_id, p.turn_id, p.tool_call_id, p.tool_name, p.effects,
                  p.args_digest, p.args_size, p.environment, p.remember_scopes, p.args_preview, p.args_blob, p.state, p.requested_at, p.timeout_at,
                  p.requested_seq, p.resolved_seq, p.resolved_at, p.resolved_by_kind,
                  p.resolved_by_device, p.deny_reason, p.remember_rule_id,
                  b.size AS "blob_size?", p.args_media_type AS "blob_media_type?",
                  p.diff_blob, p.diff_summary, d.size AS "diff_size?"
           FROM approvals p LEFT JOIN blobs b ON b.digest = p.args_blob
             LEFT JOIN blobs d ON d.digest = p.diff_blob
           WHERE p.approval_id = ?1"#,
        id,
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    row.map(ApprovalRecord::try_from).transpose()
}

/// Reads a bounded page in requested-sequence order using the matching index.
pub(crate) async fn list_approvals(
    conn: &mut SqliteConnection,
    filter: ApprovalListFilter,
    before: Option<EventSeq>,
    limit: u32,
) -> StoreResult<Vec<ApprovalRecord>> {
    if !(1..=256).contains(&limit) {
        return Err(crate::error::invalid("approval_limit"));
    }
    let before = before.map(seq).transpose()?.map_or(i64::MAX, |seq| seq - 1);
    let limit = i64::from(limit);
    let ids = match filter {
        ApprovalListFilter::Pending => sqlx::query_scalar!("SELECT approval_id FROM approvals WHERE state = 'pending' AND requested_seq <= ?1 ORDER BY requested_seq DESC LIMIT ?2", before, limit).fetch_all(&mut *conn).await.sql(ENTITY)?,
        ApprovalListFilter::Recent => sqlx::query_scalar!("SELECT approval_id FROM approvals WHERE requested_seq <= ?1 ORDER BY requested_seq DESC LIMIT ?2", before, limit).fetch_all(&mut *conn).await.sql(ENTITY)?,
    };
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        let id = bytes_from(&id, ENTITY, "approval_id")?;
        let row = select_approval(conn, id)
            .await?
            .ok_or_else(|| corrupt(ENTITY, "approval_id"))?;
        rows.push(row);
    }
    Ok(rows)
}

/// Reads approvals belonging to open calls in id order.
pub(crate) async fn read_active_approvals(
    conn: &mut SqliteConnection,
) -> StoreResult<Vec<ApprovalRecord>> {
    let ids = sqlx::query_scalar!("SELECT a.approval_id FROM tool_calls t INDEXED BY tool_calls_active CROSS JOIN approvals a ON t.tool_call_id = a.tool_call_id WHERE t.state <> 'completed' ORDER BY a.approval_id")
        .fetch_all(&mut *conn)
        .await
        .sql(ENTITY)?;
    let mut approvals = Vec::with_capacity(ids.len());
    for id in ids {
        let id: ApprovalId = bytes_from(&id, ENTITY, "approval_id")?;
        approvals.extend(select_approval(conn, id).await?);
    }
    Ok(approvals)
}

pub(crate) async fn seen_approval_ids(
    conn: &mut SqliteConnection,
) -> StoreResult<BTreeSet<ApprovalId>> {
    let ids = sqlx::query_scalar!("SELECT approval_id FROM approvals")
        .fetch_all(&mut *conn)
        .await
        .sql(ENTITY)?;
    ids.iter()
        .map(|id| bytes_from(id, ENTITY, "approval_id"))
        .collect()
}
