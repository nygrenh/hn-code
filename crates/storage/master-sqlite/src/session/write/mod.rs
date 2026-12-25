//! Encoding of session columns, and the row writes.
use crate::prelude::*;

use catalog::{
    AttentionRecord, AttentionState, ResolvedApproval, SessionAvailability, SessionIndexParts,
    SessionLifecycle, SessionStatus, SessionSummary,
};
use id_base::{ProjectId, SessionId, TurnId};

use crate::columns::{
    ActorColumns, error_reason_text, mode_text, outcome_text, resolved_by_bytes, title_source_text,
};

const ENTITY: CatalogEntity = CatalogEntity::Session;

struct AttentionColumns {
    approval: Option<Vec<u8>>,
    at: Option<i64>,
    choice: Option<Vec<u8>>,
    detail: Option<Vec<u8>>,
    kind: &'static str,
    plan: Option<Vec<u8>>,
    seq: Option<i64>,
    turn: Option<Vec<u8>>,
}

struct LifecycleColumns {
    archived_at: Option<i64>,
    archived_by: ActorColumns,
    delete_at: Option<i64>,
    deleted_by: ActorColumns,
    text: &'static str,
}

struct ResolvedColumns {
    approval: Option<Vec<u8>>,
    by: Option<Vec<u8>>,
    outcome: Option<&'static str>,
}

/// The new-row fields shared by create and adopt.
pub(super) struct NewRow<'a> {
    pub(super) created_at: Timestamp,
    pub(super) created_by: Actor,
    pub(super) lifecycle: &'static str,
    pub(super) project_id: ProjectId,
    pub(super) session_id: SessionId,
    pub(super) summary: &'a SessionSummary,
}

struct SummaryColumns<'a> {
    default_profile: Option<Vec<u8>>,
    error_reason: Option<&'static str>,
    fold: String,
    indexed: i64,
    last_activity: i64,
    mode: &'static str,
    pending_approval: Option<Vec<u8>>,
    pending_approvals: i64,
    pending_choice: Option<Vec<u8>>,
    queued: i64,
    source: &'static str,
    status: &'static str,
    title: &'a str,
    version: i64,
}

impl From<Option<&AttentionRecord>> for AttentionColumns {
    fn from(record: Option<&AttentionRecord>) -> Self {
        let Some(record) = record else {
            return Self {
                approval: None,
                at: None,
                choice: None,
                detail: None,
                kind: "none",
                plan: None,
                seq: None,
                turn: None,
            };
        };
        let bytes = |turn: Option<TurnId>| turn.map(|turn| turn.as_bytes().to_vec());
        let (kind, turn, approval, choice, plan) = match record.state {
            AttentionState::None => ("none", None, None, None, None),
            AttentionState::AwaitingApproval {
                approval_id,
                turn_id,
            } => (
                "awaiting_approval",
                bytes(turn_id),
                Some(approval_id.as_bytes().to_vec()),
                None,
                None,
            ),
            AttentionState::AwaitingChoice { choice_id } => (
                "awaiting_choice",
                None,
                None,
                Some(choice_id.as_bytes().to_vec()),
                None,
            ),
            AttentionState::PlanReady { plan_id, turn_id } => (
                "plan_ready",
                bytes(turn_id),
                None,
                None,
                Some(plan_id.as_bytes().to_vec()),
            ),
            AttentionState::TurnFinished { turn_id } => {
                ("turn_finished", bytes(Some(turn_id)), None, None, None)
            }
            AttentionState::TurnFailed { turn_id } => {
                ("turn_failed", bytes(Some(turn_id)), None, None, None)
            }
            AttentionState::Interrupted { turn_id } => {
                ("interrupted", bytes(turn_id), None, None, None)
            }
        };
        Self {
            approval,
            at: Some(record.at.unix_millis()),
            choice,
            detail: record
                .detail
                .as_ref()
                .map(|detail| detail.as_bytes().to_vec()),
            kind,
            plan,
            seq: Some(record.seq.get()),
            turn,
        }
    }
}

impl From<SessionLifecycle> for LifecycleColumns {
    fn from(lifecycle: SessionLifecycle) -> Self {
        let (text, archival, delete) = match lifecycle {
            SessionLifecycle::Creating => ("creating", None, None),
            SessionLifecycle::Active => ("active", None, None),
            SessionLifecycle::Archived(archival) => ("archived", Some(archival), None),
            SessionLifecycle::Deleting(request) => ("deleting", None, Some(request)),
        };
        Self {
            archived_at: archival.map(|archival| archival.at.unix_millis()),
            archived_by: ActorColumns::from(archival.map(|archival| archival.by)),
            delete_at: delete.map(|request| request.at.unix_millis()),
            deleted_by: ActorColumns::from(delete.map(|request| request.by)),
            text,
        }
    }
}

impl From<Option<ResolvedApproval>> for ResolvedColumns {
    fn from(resolved: Option<ResolvedApproval>) -> Self {
        Self {
            approval: resolved.map(|resolved| resolved.approval_id.as_bytes().to_vec()),
            by: resolved.map(|resolved| resolved_by_bytes(resolved.by)),
            outcome: resolved.map(|resolved| outcome_text(resolved.outcome)),
        }
    }
}

impl<'a> From<&'a SessionSummary> for SummaryColumns<'a> {
    fn from(summary: &'a SessionSummary) -> Self {
        let (status, error_reason, pending_approval) = match summary.status {
            SessionStatus::Idle => ("idle", None, None),
            SessionStatus::Queued => ("queued", None, None),
            SessionStatus::Running => ("running", None, None),
            SessionStatus::AwaitingApproval(approval, _) => (
                "awaiting_approval",
                None,
                Some(approval.as_bytes().to_vec()),
            ),
            SessionStatus::AwaitingChoice(_) => ("awaiting_choice", None, None),
            SessionStatus::Error(reason) => ("error", Some(error_reason_text(reason)), None),
        };
        Self {
            default_profile: summary
                .default_profile
                .map(|profile| profile.as_bytes().to_vec()),
            error_reason,
            fold: summary.title.fold(),
            indexed: summary.indexed_through.get(),
            last_activity: summary.last_activity_at.unix_millis(),
            mode: mode_text(summary.mode),
            pending_approval,
            pending_approvals: i64::from(summary.status.pending_approvals()),
            pending_choice: summary
                .status
                .open_choice()
                .map(|choice| choice.as_bytes().to_vec()),
            queued: i64::from(summary.queued.get()),
            source: title_source_text(summary.title_source),
            status,
            title: summary.title.as_str(),
            version: summary.summary_version.get(),
        }
    }
}

/// Splits availability into its two columns.
pub(super) fn availability_columns(
    availability: &SessionAvailability,
) -> (&'static str, Option<&str>) {
    match availability {
        SessionAvailability::Ok => ("ok", None),
        SessionAvailability::Unavailable(reason) => ("unavailable", Some(reason.as_str())),
        SessionAvailability::Missing(reason) => ("missing", Some(reason.as_str())),
    }
}

/// Writes create tx2: the real summary, `active` and a new seq.
pub(super) async fn finish_create(
    conn: &mut SqliteConnection,
    session_id: SessionId,
    summary: &SessionSummary,
    seq: ChangeSeq,
) -> StoreResult<()> {
    let columns = SummaryColumns::from(summary);
    let seq = seq.get();
    let session_id_arg = session_id.as_bytes().as_slice();
    sqlx::query!(
        "UPDATE sessions SET lifecycle = 'active', title = ?2, title_fold = ?3, title_source = ?4,
            status = ?5, error_reason = ?6, mode = ?7, default_profile_id = ?8, queued_count = ?9,
            pending_approval_id = ?10, pending_approvals = ?11, last_activity_at = ?12,
            indexed_through_seq = ?13, summary_version = ?14, change_seq = ?15,
            pending_choice_id = ?16
         WHERE session_id = ?1 AND lifecycle = 'creating'",
        session_id_arg,
        columns.title,
        columns.fold,
        columns.source,
        columns.status,
        columns.error_reason,
        columns.mode,
        columns.default_profile,
        columns.queued,
        columns.pending_approval,
        columns.pending_approvals,
        columns.last_activity,
        columns.indexed,
        columns.version,
        seq,
        columns.pending_choice,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

/// Inserts a row with no attention, seq taken by the caller.
pub(super) async fn insert(
    conn: &mut SqliteConnection,
    row: NewRow<'_>,
    seq: ChangeSeq,
) -> StoreResult<()> {
    let columns = SummaryColumns::from(row.summary);
    let created_by = ActorColumns::from(row.created_by);
    let created_at = row.created_at.unix_millis();
    let seq = seq.get();
    let session_id_arg = row.session_id.as_bytes().as_slice();
    let project_id_arg = row.project_id.as_bytes().as_slice();
    sqlx::query!(
        "INSERT INTO sessions (session_id, project_id, lifecycle, title, title_fold, title_source,
            status, error_reason, mode, default_profile_id, queued_count, pending_approval_id,
            pending_approvals, last_activity_at, indexed_through_seq, summary_version,
            created_by_kind, created_by_device, created_at, change_seq, pending_choice_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
            ?19, ?20, ?21)",
        session_id_arg,
        project_id_arg,
        row.lifecycle,
        columns.title,
        columns.fold,
        columns.source,
        columns.status,
        columns.error_reason,
        columns.mode,
        columns.default_profile,
        columns.queued,
        columns.pending_approval,
        columns.pending_approvals,
        columns.last_activity,
        columns.indexed,
        columns.version,
        created_by.kind,
        created_by.device,
        created_at,
        seq,
        columns.pending_choice,
    )
    .execute(conn)
    .await
    .sql_unique(ENTITY, &[("sessions.session_id", "session_id")])?;
    Ok(())
}

/// Writes an applied index update under the `summary_version` guard; returns whether
/// the row changed.
pub(super) async fn store_index_update(
    conn: &mut SqliteConnection,
    parts: &SessionIndexParts,
) -> StoreResult<bool> {
    let summary = SummaryColumns::from(&parts.summary);
    let attention = AttentionColumns::from(parts.attention.as_ref());
    let resolved = ResolvedColumns::from(parts.last_resolved);
    let resolved_choice = parts
        .last_resolved_choice
        .map(|choice| choice.as_bytes().to_vec());
    let resolved_plan = parts
        .last_resolved_plan
        .map(|plan| plan.as_bytes().to_vec());
    let seq = parts.change_seq.get();
    let session_id_arg = parts.session_id.as_bytes().as_slice();
    let updated = sqlx::query!(
        "UPDATE sessions SET title = ?2, title_fold = ?3, title_source = ?4, status = ?5,
            error_reason = ?6, mode = ?7, default_profile_id = ?8, queued_count = ?9,
            pending_approval_id = ?10, pending_approvals = ?11, last_activity_at = ?12,
            indexed_through_seq = ?13, summary_version = ?14, attention_kind = ?15,
            attention_turn_id = ?16, attention_at = ?17, attention_seq = ?18,
            attention_approval_id = ?19, attention_detail = ?20, last_resolved_approval_id = ?21,
            last_resolved_outcome = ?22, last_resolved_by = ?23, change_seq = ?24,
            attention_plan_id = ?25, last_resolved_plan_id = ?26, pending_choice_id = ?27,
            attention_choice_id = ?28, last_resolved_choice_id = ?29
         WHERE session_id = ?1 AND summary_version < ?14",
        session_id_arg,
        summary.title,
        summary.fold,
        summary.source,
        summary.status,
        summary.error_reason,
        summary.mode,
        summary.default_profile,
        summary.queued,
        summary.pending_approval,
        summary.pending_approvals,
        summary.last_activity,
        summary.indexed,
        summary.version,
        attention.kind,
        attention.turn,
        attention.at,
        attention.seq,
        attention.approval,
        attention.detail,
        resolved.approval,
        resolved.outcome,
        resolved.by,
        seq,
        attention.plan,
        resolved_plan,
        summary.pending_choice,
        attention.choice,
        resolved_choice,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(updated.rows_affected() == 1)
}

/// Writes a lifecycle transition and its seq.
pub(super) async fn store_lifecycle(
    conn: &mut SqliteConnection,
    session_id: SessionId,
    lifecycle: SessionLifecycle,
    seq: ChangeSeq,
) -> StoreResult<()> {
    let columns = LifecycleColumns::from(lifecycle);
    let seq = seq.get();
    let session_id_arg = session_id.as_bytes().as_slice();
    sqlx::query!(
        "UPDATE sessions SET lifecycle = ?2, archived_at = ?3, archived_by_kind = ?4,
            archived_by_device = ?5, delete_requested_at = ?6, deleted_by_kind = ?7,
            deleted_by_device = ?8, change_seq = ?9
         WHERE session_id = ?1",
        session_id_arg,
        columns.text,
        columns.archived_at,
        columns.archived_by.kind,
        columns.archived_by.device,
        columns.delete_at,
        columns.deleted_by.kind,
        columns.deleted_by.device,
        seq,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}
