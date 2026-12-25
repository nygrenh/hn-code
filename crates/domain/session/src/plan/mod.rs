//! The session aggregate and its composed transactions (S3-3 §3.5).
use crate::prelude::*;

use event_log::ChainHead;
use id_base::{MasterId, ProfileId, ProjectId, SessionId};
use time_base::Timestamp;
use work_queue::{Actor, ItemState, Mode, QueueConfig, QueueLimits, SetPolicy, Title, WorkQueue};

use crate::{
    CommitBuilder, ErrorReason, IdSource, PlannedCommit, SessionCreated, SessionMeta,
    SessionSnapshot, SessionState, SessionSummary, StatusInputs, TitleSet, TitleSource,
    convert::queue_error, derive_status,
};

pub use choice::ChoiceNeed;
pub use claim::{MessageSource, ModelChoice, TurnClaim, TurnPlacement};
pub use complete::{Completion, CompletionPath, OpenBlockEnd, StopOrigin};
pub use recover::{RecoveryInput, SpoolOwner, SpooledOutput};
pub use summary::{FailedSummary, SummaryClaim, TurnSummary, WrittenSummary};
pub use workspace::WorkspaceEnd;

mod choice;
mod claim;
mod complete;
mod control;
mod proposal;
mod recover;
mod summary;
mod workspace;

/// What binds a chain to its session and master.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SessionKey {
    /// The session.
    pub session_id: SessionId,
    /// The owning master.
    pub master_id: MasterId,
}

/// The choices a new session starts with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSeed {
    /// The session and master.
    pub key: SessionKey,
    /// The project.
    pub project_id: ProjectId,
    /// The initial mode.
    pub mode: Mode,
    /// The initial default profile.
    pub default_profile_id: Option<ProfileId>,
    /// A further policy, written as `PolicySet`.
    pub policy: Option<SetPolicy>,
    /// A chosen title, written as `TitleSet`.
    pub title: Option<Title>,
    /// Who creates it.
    pub created_by: Actor,
    /// When.
    pub created_at: Timestamp,
    /// The queue bounds.
    pub limits: QueueLimits,
}

impl SessionSeed {
    /// Returns the `session_meta` row.
    pub const fn meta(&self) -> SessionMeta {
        SessionMeta {
            session_id: self.key.session_id,
            master_id: self.key.master_id,
            project_id: self.project_id,
            created_at: self.created_at,
            created_by: self.created_by,
        }
    }
}

/// The session aggregate: validation state, queue, head and summary.
///
/// Every plan takes `&self` and returns a [`PlannedCommit`]. Commit it, then adopt its
/// next session; on any failure keep nothing, because the actor then restarts.
#[derive(Clone, Debug)]
pub struct Session {
    pub(crate) state: SessionState,
    pub(crate) queue: WorkQueue,
    pub(crate) head: Option<ChainHead>,
    pub(crate) summary: Option<SessionSummary>,
    pub(crate) mark: Option<ErrorReason>,
}

impl Session {
    /// Plans the genesis commit: `SessionCreated`, then optional `PolicySet` and `TitleSet`.
    ///
    /// # Errors
    ///
    /// The errors of [`CommitBuilder::event`] and `ids`. Nothing is written.
    pub fn create(seed: &SessionSeed, ids: &mut dyn IdSource) -> Result<PlannedCommit, Error> {
        let config = QueueConfig {
            limits: seed.limits,
        };
        let base = Self {
            state: SessionState::empty(seed.key)?,
            queue: WorkQueue::restore(config, Vec::new()).map_err(queue_error)?,
            head: None,
            summary: None,
            mark: None,
        };
        let mut builder = base.begin(seed.created_at);
        builder.event(
            ids.event_id()?,
            seed.created_by,
            SessionCreated {
                master_id: seed.key.master_id,
                project_id: seed.project_id,
                mode: seed.mode,
                default_profile_id: seed.default_profile_id,
            },
        )?;
        if let Some(policy) = &seed.policy {
            let event = builder
                .session()
                .state
                .policy()
                .plan_set(None, policy, ids)?;
            builder.event(ids.event_id()?, seed.created_by, event)?;
        }
        if let Some(title) = &seed.title {
            let event = TitleSet {
                title: title.clone(),
                source: TitleSource::User,
                item_id: None,
            };
            builder.event(ids.event_id()?, seed.created_by, event)?;
        }
        builder.finish()
    }

    /// Restores the aggregate from a store snapshot.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Corrupt`] when the rows contradict each other or the queue rows break
    /// the queue's invariants.
    pub fn restore(snapshot: SessionSnapshot, limits: QueueLimits) -> Result<Self, Error> {
        let state = SessionState::restore(&snapshot)?;
        let config = QueueConfig { limits };
        let queue = WorkQueue::restore(config, snapshot.items).map_err(|source| {
            session_err!(
                Corrupt {
                    entity: SessionEntity::WorkItem,
                    detail: "queue"
                },
                "stored queue rows are inconsistent",
                source
            )
        })?;
        Ok(Self {
            state,
            queue,
            head: Some(snapshot.summary.head),
            mark: snapshot.summary.status.error_reason(),
            summary: Some(snapshot.summary),
        })
    }

    /// Starts a transaction at time `at`.
    pub fn begin(&self, at: Timestamp) -> CommitBuilder<'_> {
        CommitBuilder::new(self, at)
    }

    /// Returns the validation state.
    pub const fn state(&self) -> &SessionState {
        &self.state
    }

    /// Returns the queue of non-terminal items.
    pub const fn queue(&self) -> &WorkQueue {
        &self.queue
    }

    /// Returns the chain head.
    pub const fn head(&self) -> Option<&ChainHead> {
        self.head.as_ref()
    }

    /// Returns the current `session_state` image.
    pub const fn summary(&self) -> Option<&SessionSummary> {
        self.summary.as_ref()
    }

    pub(crate) fn next_summary(
        &self,
        previous: Option<&SessionSummary>,
        at: Timestamp,
        active: bool,
    ) -> Result<SessionSummary, Error> {
        let head = self
            .head
            .ok_or_else(|| crate::failure::violated(ValidationRule::MissingGenesis))?;
        let policy = self.state.policy();
        let pending_approval = self
            .state
            .running()
            .and_then(|running| running.pending_approval());
        let pending_choice = self.state.choices().pending().map(|open| open.choice_id);
        let inputs =
            StatusInputs::from_queue(&self.queue, pending_approval, pending_choice, self.mark);
        let queued = self
            .queue
            .items()
            .filter(|item| item.state() == &ItemState::Queued)
            .count();
        let mut summary = SessionSummary {
            head,
            title: self.state.title().clone(),
            title_origin: self.state.title_origin(),
            mode: policy.mode(),
            default_profile_id: policy.default_profile(),
            approval_timeout: policy.approval_timeout(),
            active_leaf: self.state.tree().active_leaf(),
            status: derive_status(inputs),
            last_activity_at: match previous {
                Some(previous) if !active => previous.last_activity_at,
                _ => at,
            },
            summary_version: previous.map_or(1, |previous| previous.summary_version),
            policy_revision: policy.revision(),
            queued_count: u32::try_from(queued).unwrap_or(u32::MAX),
            pending_approval,
            pending_approval_count: self.state.running().map_or(0, |run| {
                u32::try_from(run.pending_approval_count()).unwrap_or(u32::MAX)
            }),
            pending_choice,
        };
        if previous.is_some_and(|previous| *previous != summary) {
            summary.summary_version = summary.summary_version.saturating_add(1);
        }
        Ok(summary)
    }
}
