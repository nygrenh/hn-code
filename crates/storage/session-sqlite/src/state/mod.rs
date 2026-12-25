//! The `session_state` singleton, the image of `SessionSummary`.
use crate::prelude::*;

use event_log::ChainHead;
use id_base::SessionId;
use session::{ErrorReason, SessionStatus, SessionSummary};
use work_queue::{ApprovalTimeout, Title};

use crate::{
    columns::{
        blob, bytes_from, int, int_from, optional_blob, optional_bytes_from, optional_int_from,
        optional_text_from, seq, seq_from, text_from, time_from,
    },
    error::corrupt,
};

const ENTITY: SessionEntity = SessionEntity::Projection;

struct StateRow {
    head_seq: i64,
    head_hash: Vec<u8>,
    title: String,
    title_source: String,
    mode: String,
    default_profile_id: Option<Vec<u8>>,
    approval_timeout_ms: Option<i64>,
    active_leaf_turn_id: Option<Vec<u8>>,
    status: String,
    error_reason: Option<String>,
    last_activity_at: i64,
    summary_version: i64,
    policy_revision: i64,
}

fn status_from(status: &str, reason: Option<&str>) -> StoreResult<SessionStatus> {
    let reason: Option<ErrorReason> = optional_text_from(reason, ENTITY, "error_reason")?;
    match (status, reason) {
        ("idle", None) => Ok(SessionStatus::Idle),
        ("queued", None) => Ok(SessionStatus::Queued),
        ("running", None) => Ok(SessionStatus::Running),
        ("awaiting_approval", None) => Ok(SessionStatus::AwaitingApproval),
        ("awaiting_choice", None) => Ok(SessionStatus::AwaitingChoice),
        ("error", Some(reason)) => Ok(SessionStatus::Error(reason)),
        _ => Err(corrupt(ENTITY, "status")),
    }
}

/// Writes the summary. Its `queued_count` and what is pending are not columns.
pub(crate) async fn write_summary(
    conn: &mut SqliteConnection,
    summary: &SessionSummary,
) -> StoreResult<()> {
    let head_seq = seq(summary.head.seq())?;
    let head_hash = blob(&summary.head.hash());
    let title = summary.title.as_str();
    let source = summary.title_origin.as_str();
    let mode = summary.mode.as_str();
    let profile = optional_blob(summary.default_profile_id.as_ref());
    let timeout = summary
        .approval_timeout
        .map(|timeout| int(timeout.as_millis(), "approval_timeout_ms"))
        .transpose()?;
    let leaf = optional_blob(summary.active_leaf.as_ref());
    let status = summary.status.as_str();
    let reason = summary.status.error_reason().map(ErrorReason::as_str);
    let activity = summary.last_activity_at.unix_millis();
    let version = int(summary.summary_version, "summary_version")?;
    let revision = int(summary.policy_revision, "policy_revision")?;
    sqlx::query!(
        "INSERT OR REPLACE INTO session_state
           (singleton, head_seq, head_hash, title, title_source, mode, default_profile_id,
            approval_timeout_ms, active_leaf_turn_id, status, error_reason, last_activity_at,
            summary_version, policy_revision)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        head_seq,
        head_hash,
        title,
        source,
        mode,
        profile,
        timeout,
        leaf,
        status,
        reason,
        activity,
        version,
        revision,
    )
    .execute(&mut *conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Reads the summary, deriving the index fields that are not columns.
pub(crate) async fn read_summary(
    conn: &mut SqliteConnection,
    session_id: SessionId,
) -> StoreResult<SessionSummary> {
    let row = sqlx::query_as!(
        StateRow,
        "SELECT head_seq, head_hash, title, title_source, mode, default_profile_id,
                approval_timeout_ms, active_leaf_turn_id, status, error_reason, last_activity_at,
                summary_version, policy_revision
         FROM session_state"
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(|| corrupt(ENTITY, "session_state"))?;
    let queued = sqlx::query_scalar!("SELECT count(*) FROM work_items WHERE state = 'queued'")
        .fetch_one(&mut *conn)
        .await
        .sql(ENTITY)?;
    let pending = sqlx::query_scalar!(
        "SELECT approval_id FROM approvals WHERE state = 'pending' ORDER BY requested_seq LIMIT 1"
    )
    .fetch_optional(&mut *conn)
    .await
    .sql(ENTITY)?;
    let pending_count =
        sqlx::query_scalar!("SELECT count(*) FROM approvals WHERE state = 'pending'")
            .fetch_one(&mut *conn)
            .await
            .sql(ENTITY)?;
    let choice =
        sqlx::query_scalar!("SELECT choice_id FROM summary_choices WHERE state = 'pending'")
            .fetch_optional(&mut *conn)
            .await
            .sql(ENTITY)?;
    let timeout: Option<u64> =
        optional_int_from(row.approval_timeout_ms, ENTITY, "approval_timeout_ms")?;
    Ok(SessionSummary {
        head: ChainHead::from_trusted(
            session_id,
            seq_from(row.head_seq, ENTITY, "head_seq")?,
            bytes_from(&row.head_hash, ENTITY, "head_hash")?,
        ),
        title: Title::new(row.title).stored(ENTITY, "title")?,
        title_origin: text_from(&row.title_source, ENTITY, "title_source")?,
        mode: text_from(&row.mode, ENTITY, "mode")?,
        default_profile_id: optional_bytes_from(
            row.default_profile_id.as_deref(),
            ENTITY,
            "default_profile_id",
        )?,
        approval_timeout: timeout
            .map(ApprovalTimeout::from_millis)
            .transpose()
            .stored(ENTITY, "approval_timeout_ms")?,
        active_leaf: optional_bytes_from(
            row.active_leaf_turn_id.as_deref(),
            ENTITY,
            "active_leaf_turn_id",
        )?,
        status: status_from(&row.status, row.error_reason.as_deref())?,
        last_activity_at: time_from(row.last_activity_at, ENTITY, "last_activity_at")?,
        summary_version: int_from(row.summary_version, ENTITY, "summary_version")?,
        policy_revision: int_from(row.policy_revision, ENTITY, "policy_revision")?,
        queued_count: int_from(queued, ENTITY, "queued_count")?,
        pending_approval_count: int_from(pending_count, ENTITY, "pending_approval_count")?,
        pending_approval: optional_bytes_from(pending.as_deref(), ENTITY, "pending_approval")?,
        pending_choice: optional_bytes_from(choice.as_deref(), ENTITY, "pending_choice")?,
    })
}
