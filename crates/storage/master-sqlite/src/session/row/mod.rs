//! The `sessions` row and its validated conversion.
use crate::prelude::*;

use catalog::{
    Archival, AttentionDetail, AttentionRecord, AttentionState, AvailabilityReason, BootEpoch,
    DeleteRequest, HeadSeq, QueuedCount, ResolvedApproval, SessionAvailability, SessionIndexEntry,
    SessionIndexParts, SessionLifecycle, SessionStatus, SessionSummary, SessionTitle,
    SummaryVersion,
};
use id_base::{ApprovalId, PlanId, ProfileId, ProjectId, SessionId, SummaryChoiceId, TurnId};

use crate::{
    columns::{
        actor_from, bytes_from, error_reason_from, int_from, mode_from, optional_actor_from,
        optional_time_from, outcome_from, resolved_by_from, time_from, title_source_from,
    },
    error::corrupt,
};

const ENTITY: CatalogEntity = CatalogEntity::Session;

/// One `sessions` row exactly as stored.
pub(crate) struct SessionRow {
    pub(crate) archived_at: Option<i64>,
    pub(crate) archived_by_device: Option<Vec<u8>>,
    pub(crate) archived_by_kind: Option<String>,
    pub(crate) attention_approval_id: Option<Vec<u8>>,
    pub(crate) attention_at: Option<i64>,
    pub(crate) attention_choice_id: Option<Vec<u8>>,
    pub(crate) attention_detail: Option<Vec<u8>>,
    pub(crate) attention_kind: String,
    pub(crate) attention_plan_id: Option<Vec<u8>>,
    pub(crate) attention_seq: Option<i64>,
    pub(crate) attention_turn_id: Option<Vec<u8>>,
    pub(crate) availability: String,
    pub(crate) availability_reason: Option<String>,
    pub(crate) change_seq: i64,
    pub(crate) created_at: i64,
    pub(crate) created_by_device: Option<Vec<u8>>,
    pub(crate) created_by_kind: String,
    pub(crate) default_profile_id: Option<Vec<u8>>,
    pub(crate) delete_requested_at: Option<i64>,
    pub(crate) deleted_by_device: Option<Vec<u8>>,
    pub(crate) deleted_by_kind: Option<String>,
    pub(crate) error_reason: Option<String>,
    pub(crate) indexed_through_seq: i64,
    pub(crate) last_activity_at: i64,
    pub(crate) last_resolved_approval_id: Option<Vec<u8>>,
    pub(crate) last_resolved_by: Option<Vec<u8>>,
    pub(crate) last_resolved_choice_id: Option<Vec<u8>>,
    pub(crate) last_resolved_outcome: Option<String>,
    pub(crate) last_resolved_plan_id: Option<Vec<u8>>,
    pub(crate) lifecycle: String,
    pub(crate) mode: String,
    pub(crate) open_epoch: Option<i64>,
    pub(crate) pending_approval_id: Option<Vec<u8>>,
    pub(crate) pending_approvals: i64,
    pub(crate) pending_choice_id: Option<Vec<u8>>,
    pub(crate) project_id: Vec<u8>,
    pub(crate) queued_count: i64,
    pub(crate) session_id: Vec<u8>,
    pub(crate) status: String,
    pub(crate) summary_version: i64,
    pub(crate) title: String,
    pub(crate) title_source: String,
}

impl TryFrom<SessionRow> for SessionIndexEntry {
    type Error = catalog::Error;

    fn try_from(row: SessionRow) -> StoreResult<Self> {
        let lifecycle = lifecycle(&row)?;
        let availability = availability(&row)?;
        let attention = attention(&row)?;
        let last_resolved = last_resolved(&row)?;
        let status = status(&row)?;
        if row.pending_approvals != i64::from(status.pending_approvals()) {
            return Err(corrupt(ENTITY, "pending_approvals"));
        }
        let queued: u16 = int_from(row.queued_count, ENTITY, "queued_count")?;
        let summary = SessionSummary {
            title: SessionTitle::try_from(row.title).stored(ENTITY, "title")?,
            title_source: title_source_from(&row.title_source)?,
            status,
            mode: mode_from(&row.mode)?,
            default_profile: row
                .default_profile_id
                .map(|id| bytes_from(id, ENTITY, "default_profile_id").map(ProfileId::from_bytes))
                .transpose()?,
            queued: QueuedCount::try_from(queued).stored(ENTITY, "queued_count")?,
            last_activity_at: time_from(row.last_activity_at, ENTITY, "last_activity_at")?,
            indexed_through: HeadSeq::try_from(row.indexed_through_seq)
                .stored(ENTITY, "indexed_through_seq")?,
            summary_version: SummaryVersion::try_from(row.summary_version)
                .stored(ENTITY, "summary_version")?,
        };
        Self::from_parts(SessionIndexParts {
            session_id: SessionId::from_bytes(bytes_from(row.session_id, ENTITY, "session_id")?),
            project_id: ProjectId::from_bytes(bytes_from(row.project_id, ENTITY, "project_id")?),
            lifecycle,
            availability,
            summary,
            attention,
            last_resolved,
            last_resolved_plan: row
                .last_resolved_plan_id
                .map(|id| bytes_from(id, ENTITY, "last_resolved_plan_id").map(PlanId::from_bytes))
                .transpose()?,
            last_resolved_choice: row
                .last_resolved_choice_id
                .map(|id| choice_from(id, "last_resolved_choice_id"))
                .transpose()?,
            open_epoch: row
                .open_epoch
                .map(|epoch| BootEpoch::try_from(epoch).stored(ENTITY, "open_epoch"))
                .transpose()?,
            created_by: actor_from(
                &row.created_by_kind,
                row.created_by_device,
                ENTITY,
                "created_by",
            )?,
            created_at: time_from(row.created_at, ENTITY, "created_at")?,
            change_seq: ChangeSeq::try_from(row.change_seq).stored(ENTITY, "change_seq")?,
        })
    }
}

fn choice_from(id: Vec<u8>, column: &'static str) -> StoreResult<SummaryChoiceId> {
    bytes_from(id, ENTITY, column).map(SummaryChoiceId::from_bytes)
}

fn attention(row: &SessionRow) -> StoreResult<Option<AttentionRecord>> {
    let turn = row
        .attention_turn_id
        .clone()
        .map(|id| bytes_from(id, ENTITY, "attention_turn_id").map(TurnId::from_bytes))
        .transpose()?;
    let approval = row
        .attention_approval_id
        .clone()
        .map(|id| bytes_from(id, ENTITY, "attention_approval_id").map(ApprovalId::from_bytes))
        .transpose()?;
    let plan = row
        .attention_plan_id
        .clone()
        .map(|id| bytes_from(id, ENTITY, "attention_plan_id").map(PlanId::from_bytes))
        .transpose()?;
    let Some(seq) = row.attention_seq else {
        return if row.attention_kind == "none" {
            Ok(None)
        } else {
            Err(corrupt(ENTITY, "attention_seq"))
        };
    };
    let required_turn = || turn.ok_or_else(|| corrupt(ENTITY, "attention_turn_id"));
    let state = match row.attention_kind.as_str() {
        "none" => AttentionState::None,
        "awaiting_approval" => AttentionState::AwaitingApproval {
            approval_id: approval.ok_or_else(|| corrupt(ENTITY, "attention_approval_id"))?,
            turn_id: turn,
        },
        "awaiting_choice" => AttentionState::AwaitingChoice {
            choice_id: row
                .attention_choice_id
                .clone()
                .ok_or_else(|| corrupt(ENTITY, "attention_choice_id"))
                .and_then(|id| choice_from(id, "attention_choice_id"))?,
        },
        "plan_ready" => AttentionState::PlanReady {
            plan_id: plan.ok_or_else(|| corrupt(ENTITY, "attention_plan_id"))?,
            turn_id: turn,
        },
        "turn_finished" => AttentionState::TurnFinished {
            turn_id: required_turn()?,
        },
        "turn_failed" => AttentionState::TurnFailed {
            turn_id: required_turn()?,
        },
        "interrupted" => AttentionState::Interrupted { turn_id: turn },
        _ => return Err(corrupt(ENTITY, "attention_kind")),
    };
    let at = optional_time_from(row.attention_at, ENTITY, "attention_at")?
        .ok_or_else(|| corrupt(ENTITY, "attention_at"))?;
    Ok(Some(AttentionRecord {
        state,
        at,
        seq: ChangeSeq::try_from(seq).stored(ENTITY, "attention_seq")?,
        detail: row
            .attention_detail
            .clone()
            .map(|detail| AttentionDetail::try_from(detail).stored(ENTITY, "attention_detail"))
            .transpose()?,
    }))
}

fn availability(row: &SessionRow) -> StoreResult<SessionAvailability> {
    let reason = row
        .availability_reason
        .as_deref()
        .map(|reason| AvailabilityReason::try_from(reason).stored(ENTITY, "availability_reason"))
        .transpose()?;
    match (row.availability.as_str(), reason) {
        ("ok", None) => Ok(SessionAvailability::Ok),
        ("unavailable", Some(reason)) => Ok(SessionAvailability::Unavailable(reason)),
        ("missing", Some(reason)) => Ok(SessionAvailability::Missing(reason)),
        _ => Err(corrupt(ENTITY, "availability")),
    }
}

fn last_resolved(row: &SessionRow) -> StoreResult<Option<ResolvedApproval>> {
    match (
        &row.last_resolved_approval_id,
        &row.last_resolved_outcome,
        &row.last_resolved_by,
    ) {
        (None, None, None) => Ok(None),
        (Some(id), Some(outcome), Some(by)) => Ok(Some(ResolvedApproval {
            approval_id: ApprovalId::from_bytes(bytes_from(
                id.clone(),
                ENTITY,
                "last_resolved_approval_id",
            )?),
            outcome: outcome_from(outcome)?,
            by: resolved_by_from(by)?,
        })),
        _ => Err(corrupt(ENTITY, "last_resolved")),
    }
}

fn lifecycle(row: &SessionRow) -> StoreResult<SessionLifecycle> {
    let archived_by = optional_actor_from(
        row.archived_by_kind.as_deref(),
        row.archived_by_device.clone(),
        ENTITY,
        "archived_by",
    )?;
    let archived_at = optional_time_from(row.archived_at, ENTITY, "archived_at")?;
    let deleted_by = optional_actor_from(
        row.deleted_by_kind.as_deref(),
        row.deleted_by_device.clone(),
        ENTITY,
        "deleted_by",
    )?;
    let delete_at = optional_time_from(row.delete_requested_at, ENTITY, "delete_requested_at")?;
    match (
        row.lifecycle.as_str(),
        archived_at,
        archived_by,
        delete_at,
        deleted_by,
    ) {
        ("creating", None, None, None, None) => Ok(SessionLifecycle::Creating),
        ("active", None, None, None, None) => Ok(SessionLifecycle::Active),
        ("archived", Some(at), Some(by), None, None) => {
            Ok(SessionLifecycle::Archived(Archival { at, by }))
        }
        ("deleting", None, None, Some(at), Some(by)) => {
            Ok(SessionLifecycle::Deleting(DeleteRequest { at, by }))
        }
        _ => Err(corrupt(ENTITY, "lifecycle")),
    }
}

fn status(row: &SessionRow) -> StoreResult<SessionStatus> {
    match (
        row.status.as_str(),
        row.error_reason.as_deref(),
        row.pending_approval_id.clone(),
        row.pending_choice_id.clone(),
    ) {
        ("idle", None, None, None) => Ok(SessionStatus::Idle),
        ("queued", None, None, None) => Ok(SessionStatus::Queued),
        ("running", None, None, None) => Ok(SessionStatus::Running),
        ("awaiting_approval", None, Some(approval), None) => Ok(SessionStatus::AwaitingApproval(
            ApprovalId::from_bytes(bytes_from(approval, ENTITY, "pending_approval_id")?),
            u32::try_from(row.pending_approvals)
                .ok()
                .and_then(std::num::NonZeroU32::new)
                .ok_or_else(|| corrupt(ENTITY, "pending_approvals"))?,
        )),
        ("awaiting_choice", None, None, Some(choice)) => {
            choice_from(choice, "pending_choice_id").map(SessionStatus::AwaitingChoice)
        }
        ("error", Some(reason), None, None) => Ok(SessionStatus::Error(error_reason_from(reason)?)),
        _ => Err(corrupt(ENTITY, "status")),
    }
}
