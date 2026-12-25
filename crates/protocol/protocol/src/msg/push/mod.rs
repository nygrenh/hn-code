//! Durable, state and control pushes (0x07xx, S3-2 §3.8): `corr = 0`, `sub != 0`.
use crate::prelude::*;

use id_base::{ApprovalId, ItemId, PlanId, ProjectId, SessionId, SummaryChoiceId};
use serde::{Deserialize, Serialize};

use crate::event::WireEvent;
use crate::msg::catalog::{ProjectInfo, SessionSummary};
use crate::msg::subscribe::{FeedCursor, QueueCursor};
use crate::msg::work::WorkItemSummary;
use crate::types::{EndReason, MAX_PUSH_ENTRIES, Page, ResetReason, SessionFlags, SessionStatus};
use crate::validate::{BoundReason, bound, list};

pub use attention::{
    AttentionChanges, AttentionEntryW, AttentionSnapshotPage, AttentionState, ResolvedApprovalW,
};

mod attention;

/// Committed events in ascending contiguous `seq`, packed to `max_body` (0x0701).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionEvents {
    /// At least one event.
    pub events: Vec<WireEvent>,
}

impl Validate for SessionEvents {
    fn validate(&self) -> Result<(), Error> {
        list("events", &self.events, 1, MAX_PUSH_ENTRIES)
    }
}

/// End of catch-up for any target (0x0702).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Live {
    /// Next sequence of the target's cursor.
    pub next: u64,
}

/// Catalog snapshot page; replace the projection at `Last` (0x0703).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionListSnapshotPage {
    /// More pages or last.
    pub page: Page,
    /// Projects.
    pub projects: Vec<ProjectInfo>,
    /// Sessions.
    pub sessions: Vec<SessionSummary>,
    /// Resume cursor (meaningful on `Last`).
    pub cursor: FeedCursor,
}

impl Validate for SessionListSnapshotPage {
    fn validate(&self) -> Result<(), Error> {
        list("projects", &self.projects, 0, MAX_PUSH_ENTRIES)?;
        list("sessions", &self.sessions, 0, MAX_PUSH_ENTRIES)
    }
}

/// One catalog change. Variant order is append-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CatalogChange {
    /// Project created or changed (archive included).
    ProjectUpsert(ProjectInfo),
    /// Reserved, never sent.
    ProjectRemoved(ProjectId),
    /// Session created or changed.
    SessionUpsert(SessionSummary),
    /// Session deleted.
    SessionRemoved(SessionId),
}

impl Validate for CatalogChange {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::ProjectUpsert(project) => project.validate(),
            Self::SessionUpsert(session) => session.validate(),
            Self::ProjectRemoved(_) | Self::SessionRemoved(_) => Ok(()),
        }
    }
}

/// A catalog change at a feed sequence.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogChangeEntry {
    /// Feed sequence.
    pub seq: u64,
    /// The change.
    pub change: CatalogChange,
}

impl Validate for CatalogChangeEntry {
    fn validate(&self) -> Result<(), Error> {
        self.change.validate()
    }
}

/// Catalog changes in feed order (0x0704).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionListChanges {
    /// Changes.
    pub changes: Vec<CatalogChangeEntry>,
}

impl Validate for SessionListChanges {
    fn validate(&self) -> Result<(), Error> {
        list("changes", &self.changes, 1, MAX_PUSH_ENTRIES)
    }
}

/// Queue snapshot page (0x0705).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueSnapshotPage {
    /// More pages or last.
    pub page: Page,
    /// Non-terminal items plus recent terminal ones.
    pub items: Vec<WorkItemSummary>,
    /// Resume cursor.
    pub cursor: QueueCursor,
}

impl Validate for QueueSnapshotPage {
    fn validate(&self) -> Result<(), Error> {
        list("items", &self.items, 0, MAX_PUSH_ENTRIES)
    }
}

/// One queue change. Variant order is append-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[expect(
    clippy::large_enum_variant,
    reason = "passive wire DTO; no performance requirement in scope"
)]
pub enum QueueChange {
    /// Item created or changed.
    Upsert(WorkItemSummary),
    /// Item left the feed.
    Removed(ItemId),
}

impl Validate for QueueChange {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Upsert(item) => item.validate(),
            Self::Removed(_) => Ok(()),
        }
    }
}

/// A queue change at a change sequence.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueChangeEntry {
    /// Queue change sequence.
    pub change_seq: u64,
    /// The change.
    pub change: QueueChange,
}

impl Validate for QueueChangeEntry {
    fn validate(&self) -> Result<(), Error> {
        self.change.validate()
    }
}

/// Queue changes in order (0x0706).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueChanges {
    /// Changes.
    pub changes: Vec<QueueChangeEntry>,
}

impl Validate for QueueChanges {
    fn validate(&self) -> Result<(), Error> {
        list("changes", &self.changes, 1, MAX_PUSH_ENTRIES)
    }
}

/// Latest session status on a session sub (0x0709).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionStatusPush {
    /// Status.
    pub status: SessionStatus,
    /// Number of pending approvals.
    pub pending_approvals: u32,
    /// The oldest pending approval.
    pub oldest_approval: Option<ApprovalId>,
    /// The plan on the active branch that waits for an answer.
    pub waiting_plan: Option<PlanId>,
    /// The question that waits for an answer.
    pub open_choice: Option<SummaryChoiceId>,
    /// Flags.
    pub flags: SessionFlags,
    /// Head sequence.
    pub head_seq: u64,
}

/// The sub is dead; resubscribe from the client's own cursor (0x070E).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscriptionReset {
    /// Why.
    pub reason: ResetReason,
    /// Advisory resume point.
    pub resume_from: u64,
}

/// The sub is dead; no automatic resubscribe except after replay (0x070F).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscriptionEnded {
    /// Why.
    pub reason: EndReason,
}

no_bounds!(Live, SubscriptionReset, SubscriptionEnded);

wire_body! {
    SessionEvents => SESSION_EVENTS,
    Live => LIVE,
    SessionListSnapshotPage => SESSION_LIST_SNAPSHOT_PAGE,
    SessionListChanges => SESSION_LIST_CHANGES,
    QueueSnapshotPage => QUEUE_SNAPSHOT_PAGE,
    QueueChanges => QUEUE_CHANGES,
    SessionStatusPush => SESSION_STATUS_PUSH,
    SubscriptionReset => SUBSCRIPTION_RESET,
    SubscriptionEnded => SUBSCRIPTION_ENDED,
}

impl Validate for SessionStatusPush {
    fn validate(&self) -> Result<(), Error> {
        if self.status == SessionStatus::AWAITING_CHOICE && self.open_choice.is_none() {
            return Err(bound("open_choice", BoundReason::OutOfRange));
        }
        crate::msg::catalog::approval_count(
            self.status,
            self.pending_approvals,
            self.oldest_approval,
        )
    }
}
