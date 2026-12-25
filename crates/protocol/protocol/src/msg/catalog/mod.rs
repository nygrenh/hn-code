//! Catalog: projects, sessions, policy reads (0x02xx, S3-2 §3.3).
use crate::prelude::*;

use id_base::{ApprovalId, IdempotencyKey, ProfileId, ProjectId, SessionId};
use serde::{Deserialize, Serialize};

use crate::types::{
    Archived, CapturePhaseW, Ext, MAX_PATH, MAX_TITLE, Mode, Replayed, SessionFlags, SessionStatus,
    TitleSource, UnixMillis, WireActor, WireDigest, ext_list,
};
use crate::validate::{list, opt_text, text};

pub use session::*;

mod session;

/// Most bytes of a project name.
pub const MAX_PROJECT_NAME: usize = 128;
const MAX_PROJECTS: usize = 256;

/// A registered project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectInfo {
    /// The project.
    pub project_id: ProjectId,
    /// Name, at most 128 bytes.
    pub name: String,
    /// Master-local repo path, at most 4096 bytes.
    pub repo_path: String,
    /// Archive state.
    pub archived: Archived,
    /// Creator.
    pub created_by: WireActor,
    /// Creation time.
    pub created_at_ms: UnixMillis,
    /// Revision for `UpdateProject` preconditions.
    pub revision: u32,
    /// Its captured environment; `None` when nothing is configured.
    pub environment: Option<EnvironmentSummaryW>,
    /// Extensions.
    pub ext: Vec<Ext>,
}

impl Validate for ProjectInfo {
    fn validate(&self) -> Result<(), Error> {
        text("name", &self.name, 1, MAX_PROJECT_NAME)?;
        text("repo_path", &self.repo_path, 1, MAX_PATH)?;
        ext_list(&self.ext)
    }
}

/// What project listings show of a captured environment.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentSummaryW {
    /// Changes with every change of the environment.
    pub revision: u32,
    /// The newest capture.
    pub captured: Option<WireDigest>,
    /// What commands use; `None` is the baseline.
    pub active: Option<WireDigest>,
    /// The capture attempt.
    pub capture: CapturePhaseW,
}

/// A session row in listings and feeds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSummary {
    /// The session.
    pub session_id: SessionId,
    /// Its project.
    pub project_id: ProjectId,
    /// Title, at most 200 bytes.
    pub title: String,
    /// Title origin.
    pub title_source: TitleSource,
    /// Derived status.
    pub status: SessionStatus,
    /// Flags.
    pub flags: SessionFlags,
    /// Last activity.
    pub last_activity_ms: UnixMillis,
    /// Head event sequence.
    pub head_seq: u64,
    /// Queued item count.
    pub queued: u16,
    /// Pending approval count.
    pub pending_approvals: u32,
    /// The oldest pending approval.
    pub oldest_approval: Option<ApprovalId>,
    /// Creator.
    pub created_by: WireActor,
    /// Creation time.
    pub created_at_ms: UnixMillis,
    /// Extensions.
    pub ext: Vec<Ext>,
}

impl Validate for SessionSummary {
    fn validate(&self) -> Result<(), Error> {
        text("title", &self.title, 0, MAX_TITLE)?;
        approval_count(self.status, self.pending_approvals, self.oldest_approval)?;
        ext_list(&self.ext)
    }
}

/// Lists projects (0x0201).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListProjects {
    /// Whether archived projects are included.
    pub include_archived: Archived,
}

/// Project listing (0x0202).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectList {
    /// At most 256 projects.
    pub projects: Vec<ProjectInfo>,
}

impl Validate for ProjectList {
    fn validate(&self) -> Result<(), Error> {
        list("projects", &self.projects, 0, MAX_PROJECTS)
    }
}

/// Registers a git repo as a project (0x0203).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterProject {
    /// Name, 1..128 bytes.
    pub name: String,
    /// Absolute master-local repo path.
    pub repo_path: String,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for RegisterProject {
    fn validate(&self) -> Result<(), Error> {
        text("name", &self.name, 1, MAX_PROJECT_NAME)?;
        text("repo_path", &self.repo_path, 1, MAX_PATH)
    }
}

/// Answer to project mutations (0x0204).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectUpdated {
    /// The project after the change.
    pub project: ProjectInfo,
    /// Replay marker.
    pub replayed: Replayed,
}

impl Validate for ProjectUpdated {
    fn validate(&self) -> Result<(), Error> {
        self.project.validate()
    }
}

/// Updates a project; `None` fields are unchanged (0x0205).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateProject {
    /// The project.
    pub project_id: ProjectId,
    /// Revision precondition.
    pub expected_revision: u32,
    /// New name.
    pub name: Option<String>,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for UpdateProject {
    fn validate(&self) -> Result<(), Error> {
        opt_text("name", self.name.as_deref(), 1, MAX_PROJECT_NAME)
    }
}

/// Archives a project whose sessions are all archived (0x0207).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveProject {
    /// The project.
    pub project_id: ProjectId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

/// Unarchives an archived project under its revision (0x021D).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnarchiveProject {
    /// The project.
    pub project_id: ProjectId,
    /// Revision precondition.
    pub expected_revision: u32,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

/// Initial session policy. The master applies its saved permissions in the same create.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPolicySpec {
    /// Mode; `None` takes the master's saved default.
    pub mode: Option<Mode>,
    /// Default model profile; `None` takes the master's saved default.
    pub default_profile: Option<ProfileId>,
}

/// Creates a session (0x0209).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSession {
    /// The project.
    pub project_id: ProjectId,
    /// Title, at most 200 bytes; `None` = auto-title after the first turn.
    pub title: Option<String>,
    /// Initial policy; `None` = the master's saved defaults.
    pub policy: Option<SessionPolicySpec>,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for CreateSession {
    fn validate(&self) -> Result<(), Error> {
        opt_text("title", self.title.as_deref(), 1, MAX_TITLE)
    }
}

no_bounds!(
    ListProjects,
    ArchiveProject,
    UnarchiveProject,
    SessionPolicySpec,
    EnvironmentSummaryW
);

wire_body! {
    ListProjects => LIST_PROJECTS,
    ProjectList => PROJECT_LIST,
    RegisterProject => REGISTER_PROJECT,
    ProjectUpdated => PROJECT_UPDATED,
    UpdateProject => UPDATE_PROJECT,
    ArchiveProject => ARCHIVE_PROJECT,
    CreateSession => CREATE_SESSION,
    UnarchiveProject => UNARCHIVE_PROJECT,
}

pub(crate) fn approval_count(
    status: SessionStatus,
    count: u32,
    oldest: Option<ApprovalId>,
) -> Result<(), Error> {
    if (count > 0) != oldest.is_some()
        || (status == SessionStatus::AWAITING_APPROVAL && count == 0)
        || (matches!(
            status,
            SessionStatus::IDLE
                | SessionStatus::QUEUED
                | SessionStatus::RUNNING
                | SessionStatus::ERROR
                | SessionStatus::AWAITING_APPROVAL
                | SessionStatus::AWAITING_CHOICE
        ) && status != SessionStatus::AWAITING_APPROVAL
            && count > 0)
    {
        return Err(crate::validate::bound(
            "pending_approvals",
            crate::validate::BoundReason::OutOfRange,
        ));
    }
    Ok(())
}
