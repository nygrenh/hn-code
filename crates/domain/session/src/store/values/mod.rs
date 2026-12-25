//! The values the session store port reads and writes.
use crate::prelude::*;

use event_log::ChainHead;
use event_records::{EncodedRecord, EventSeq};
use id_base::{
    ApprovalId, MasterId, ProfileId, ProjectId, SessionId, SummaryChoiceId, ToolCallId, TurnId,
};
use std::collections::BTreeSet;
use time_base::Timestamp;
use work_queue::{Actor, ApprovalTimeout, ExecutionAttempt, Mode, Title, WorkItem};

use crate::{
    AllowRuleRecord, ApprovalRecord, BlockRecord, MessagePlace, ModelCallRecord, OpenSummary,
    PlanDecisionRecord, PlanHead, RootHead, SessionKey, SessionStatus, SummaryChoiceRecord,
    ToolCallRecord, TurnRecord, WorkspaceActionRecord,
};

text_enum!(
    /// `session_state.title_source`.
    TitleOrigin, "title_source" {
        /// Never set.
        None = "none",
        /// Generated.
        Auto = "auto",
        /// Renamed by a device.
        User = "user",
    }
);

/// How to open an existing session database.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OpenMode {
    /// The actor's writer plus readers.
    Writer,
    /// Reads only: an archived session or startup adoption.
    ReadOnly,
}

/// The lease fence that excludes stale actors.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Fence(u64);

impl Fence {
    /// Wraps a stored fence.
    pub const fn new(fence: u64) -> Self {
        Self(fence)
    }

    /// Returns the number.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// `actor_lease.holder`: random per activation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ActorInstance([u8; 16]);

impl ActorInstance {
    /// Wraps instance bytes.
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Borrows the bytes.
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// Proof of holding the actor lease, checked again by every write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lease {
    instance: ActorInstance,
    fence: Fence,
    prior_clean: bool,
}

impl Lease {
    /// Builds a lease. Only a store's `acquire` does this.
    pub const fn new(instance: ActorInstance, fence: Fence, prior_clean: bool) -> Self {
        Self {
            instance,
            fence,
            prior_clean,
        }
    }

    /// Returns the holder.
    pub const fn instance(&self) -> ActorInstance {
        self.instance
    }

    /// Returns the fence every commit checks.
    pub const fn fence(&self) -> Fence {
        self.fence
    }

    /// Returns whether the previous holder closed cleanly.
    pub const fn prior_clean(&self) -> bool {
        self.prior_clean
    }
}

/// The `session_meta` singleton.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionMeta {
    /// The session.
    pub session_id: SessionId,
    /// The owning master.
    pub master_id: MasterId,
    /// The project.
    pub project_id: ProjectId,
    /// When it was created.
    pub created_at: Timestamp,
    /// Who created it.
    pub created_by: Actor,
}

impl SessionMeta {
    /// Returns the session and master.
    pub const fn key(&self) -> SessionKey {
        SessionKey {
            session_id: self.session_id,
            master_id: self.master_id,
        }
    }
}

/// The `session_state` row, plus the two queue-derived index fields of `IndexUpdate`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSummary {
    /// `head_seq` and `head_hash`.
    pub head: ChainHead,
    /// The title.
    pub title: Title,
    /// `title_source`.
    pub title_origin: TitleOrigin,
    /// The mode.
    pub mode: Mode,
    /// The default profile.
    pub default_profile_id: Option<ProfileId>,
    /// The approval timeout.
    pub approval_timeout: Option<ApprovalTimeout>,
    /// `active_leaf_turn_id`.
    pub active_leaf: Option<TurnId>,
    /// `status` and `error_reason`.
    pub status: SessionStatus,
    /// The last event or queue change.
    pub last_activity_at: Timestamp,
    /// +1 in every commit that changes an index field.
    pub summary_version: u64,
    /// The policy revision.
    pub policy_revision: u64,
    /// Queued non-control items; not a `session_state` column.
    pub queued_count: u32,
    /// The pending approval; not a `session_state` column.
    pub pending_approval: Option<ApprovalId>,
    /// Number of pending approvals.
    pub pending_approval_count: u32,
    /// The open question which model writes a summary.
    pub pending_choice: Option<SummaryChoiceId>,
}

/// The `queue_meta` singleton.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueMeta {
    /// The per-session queue revision.
    pub revision: u64,
    /// The next `queue_changes.change_seq`.
    pub next_change_seq: u64,
    /// The highest pruned `change_seq`.
    pub change_floor: u64,
}

/// Folded state of the active model parent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActiveParentProgress {
    pub parent: ToolCallId,
    pub digest: event_records::ChildDigest,
    pub open_children: u32,
    pub aborted: bool,
}

/// Durable summary of model admission and child lifecycle progress.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RunningToolProgress {
    pub next_model_ordinal: u32,
    pub permission_cutoff: bool,
    pub world_changing_started: bool,
    pub active_parent: Option<ActiveParentProgress>,
}

/// The running turn's rows.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RunningRows {
    /// Its blocks.
    pub blocks: Vec<BlockRecord>,
    /// Its model calls.
    pub model_calls: Vec<ModelCallRecord>,
    /// Its open tool calls.
    pub tool_calls: Vec<ToolCallRecord>,
    pub tool_progress: RunningToolProgress,
}

/// What an opening actor loads (S3-3 §8.5 step 5). Transcript content stays behind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSnapshot {
    /// `session_meta`.
    pub meta: SessionMeta,
    /// `session_state`.
    pub summary: SessionSummary,
    /// Every `allow_rules` row, removed ones too.
    pub rules: Vec<AllowRuleRecord>,
    /// Every `turns` row.
    pub turns: Vec<TurnRecord>,
    /// The pointers of every `context_roots` row.
    pub roots: Vec<RootHead>,
    /// The `context_summaries` row in state `running`.
    pub open_summary: Option<OpenSummary>,
    /// Every `summary_choices` row.
    pub choices: Vec<SummaryChoiceRecord>,
    /// The place of every `messages` row.
    pub messages: Vec<MessagePlace>,
    /// Every `plans` row without its text.
    pub plans: Vec<PlanHead>,
    /// The latest `plan_decisions` row of each plan.
    pub plan_decisions: Vec<PlanDecisionRecord>,
    /// The rows of the running turn, if a turn is `running`.
    pub running: Option<RunningRows>,
    /// Approval rows associated with active calls.
    pub approvals: Vec<ApprovalRecord>,
    /// Compact identity set for replay duplicate validation.
    pub seen_approvals: BTreeSet<ApprovalId>,
    /// Compact identity set for replay duplicate validation.
    pub seen_tool_ids: BTreeSet<ToolCallId>,
    /// `workspace_actions` rows not finished.
    pub open_actions: Vec<WorkspaceActionRecord>,
    /// Non-terminal `work_items` with payloads and resources.
    pub items: Vec<WorkItem>,
    /// `execution_attempts` rows in state `started`.
    pub attempts: Vec<ExecutionAttempt>,
    /// `queue_meta`.
    pub queue: QueueMeta,
}

/// One page of the event log.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventPage {
    /// Records in sequence order, as stored.
    pub records: Vec<EncodedRecord>,
    /// Where the next page starts; `None` at the head.
    pub next: Option<EventSeq>,
}

/// One item changed since a cursor, coalesced to its current row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueChange {
    /// The latest `change_seq` that touched it.
    pub change_seq: u64,
    /// Its current row.
    pub item: WorkItem,
}

/// Queue changes after a cursor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueDelta {
    /// In `change_seq` order.
    pub changes: Vec<QueueChange>,
}

/// The answer to a queue cursor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueueRead {
    /// The changes since the cursor.
    Delta(QueueDelta),
    /// The cursor is below `change_floor`.
    SnapshotRequired,
}

/// Non-terminal items plus the most recently finished ones.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueSnapshot {
    /// `queue_meta`.
    pub meta: QueueMeta,
    /// The items.
    pub items: Vec<WorkItem>,
}
