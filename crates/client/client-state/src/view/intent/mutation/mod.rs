//! Durable changes and their parameters.
use crate::prelude::*;

use std::fmt;

use id_base::{ApprovalId, ItemId, MasterId, ProfileId, ProjectId, SessionId};
use protocol::WriteOnlySecret;

use super::super::catalog::ProfileParams;
use super::super::codes::{ItemKind, Mode, ToolEffect};
#[cfg(doc)]
use super::IntentFailure;

/// An API key on its way to a master: put-only. Zeroized on drop, redacted in
/// `Debug`, and with no accessor.
#[derive(Eq, PartialEq)]
pub struct SecretBytes(WriteOnlySecret);

impl SecretBytes {
    /// Takes ownership of key bytes.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(WriteOnlySecret::new(bytes))
    }

    /// A fresh wire copy; each send owns its own zeroizing buffer.
    pub(crate) fn to_wire(&self) -> WriteOnlySecret {
        WriteOnlySecret::new(self.0.expose().to_vec())
    }
}

impl fmt::Debug for SecretBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretBytes(<redacted>)")
    }
}

/// When a follow-up turn is delivered (D2.3).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Delivery {
    /// Queued as the next turn.
    NextTurn,
    /// Delivered into the running turn at the next tool-round boundary.
    Steer,
}

/// Per-turn overrides; `None` means the session default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TurnOverrides {
    /// Model profile override.
    pub profile: Option<ProfileId>,
    /// Mode override.
    pub mode: Option<Mode>,
}

/// Initial policy of a new session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionPolicyChoice {
    /// Mode.
    pub mode: Mode,
    /// Default model profile.
    pub default_profile: Option<ProfileId>,
}

/// What a stop reaches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopRequest {
    /// The running turn, if any.
    RunningTurn,
    /// One item.
    Item(ItemId),
    /// Everything queued or running.
    Everything,
}

/// The answer to an approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApprovalDecision {
    /// Run the call.
    Approve,
    /// Refuse it.
    Deny {
        /// Reason shown to the model, at most 1024 bytes; may be empty.
        reason: String,
    },
}

/// How an allow-rule matches a call's arguments.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuleMatcher {
    /// Any arguments.
    Any,
    /// A command whose argv starts with these entries.
    ArgvPrefix(Vec<String>),
    /// Paths matching a glob.
    PathGlob(String),
}

/// A session allow-rule to add with an approval (`remember`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowRule {
    /// Tool name, or `*` for any tool.
    pub tool: String,
    /// Effect the rule allows.
    pub effect: ToolEffect,
    /// How it matches arguments.
    pub matcher: RuleMatcher,
}

/// Where an Apply merges the session branch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplyTarget {
    /// The project's default branch.
    DefaultBranch,
    /// A named branch.
    Branch(String),
}

/// A durable change. Goes through the outbox: keyed, retried with the same key,
/// and sent in intent order per session.
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Mutation {
    /// Registers a repository as a project.
    RegisterProject {
        /// The master.
        master: MasterId,
        /// Name.
        name: String,
        /// Absolute master-local path.
        repo_path: String,
        /// Default branch; `None` means detect.
        default_branch: Option<String>,
    },
    /// Creates a session.
    CreateSession {
        /// The project.
        project: Q<ProjectId>,
        /// Title; `None` means auto-title after the first turn.
        title: Option<String>,
        /// Initial policy; `None` means the master default.
        policy: Option<SessionPolicyChoice>,
    },
    /// Renames a session.
    RenameSession {
        /// The session.
        session: Q<SessionId>,
        /// New title.
        title: String,
    },
    /// Sends a user turn.
    SendTurn {
        /// The session.
        session: Q<SessionId>,
        /// Markdown text.
        markdown: String,
        /// Per-turn overrides.
        overrides: TurnOverrides,
        /// Next turn or steer.
        delivery: Delivery,
    },
    /// Stops work.
    Stop {
        /// The session.
        session: Q<SessionId>,
        /// What to stop.
        request: StopRequest,
    },
    /// Adds a model profile.
    AddProfile {
        /// The master.
        master: MasterId,
        /// Name.
        name: String,
        /// Provider kind.
        provider_kind: String,
        /// Model.
        model: String,
        /// Custom base URL.
        base_url: Option<String>,
        /// Parameters.
        params: ProfileParams,
        /// API key.
        secret: Option<SecretBytes>,
    },
    /// Answers a pending approval. First writer wins: a late answer fails with
    /// [`IntentFailure::ApprovalResolved`].
    RespondApproval {
        /// The session.
        session: Q<SessionId>,
        /// The approval.
        approval: ApprovalId,
        /// Approve or deny.
        decision: ApprovalDecision,
        /// A session allow-rule to add with the answer.
        remember: Option<AllowRule>,
    },
    /// Runs a command in the session worktree (workspace lane; not mode-gated).
    Execute {
        /// The session.
        session: Q<SessionId>,
        /// Command and arguments, 1..64 entries.
        argv: Vec<String>,
        /// Working directory relative to the worktree root.
        cwd: String,
        /// Timeout in seconds, 1..1800.
        timeout_s: u32,
    },
    /// Commits the session worktree.
    Commit {
        /// The session.
        session: Q<SessionId>,
        /// Commit message.
        message: String,
    },
    /// Applies the session branch to the repository.
    Apply {
        /// The session.
        session: Q<SessionId>,
        /// Target branch.
        target: ApplyTarget,
    },
}

impl Mutation {
    /// The master this change goes to.
    pub fn master(&self) -> MasterId {
        match self {
            Self::RegisterProject { master, .. } | Self::AddProfile { master, .. } => *master,
            Self::CreateSession { project, .. } => project.master(),
            Self::RenameSession { session, .. }
            | Self::SendTurn { session, .. }
            | Self::Stop { session, .. }
            | Self::RespondApproval { session, .. }
            | Self::Execute { session, .. }
            | Self::Commit { session, .. }
            | Self::Apply { session, .. } => session.master(),
        }
    }

    /// The session whose submission order this change keeps, if any.
    pub fn session(&self) -> Option<SessionId> {
        match self {
            Self::RenameSession { session, .. }
            | Self::SendTurn { session, .. }
            | Self::Stop { session, .. }
            | Self::RespondApproval { session, .. }
            | Self::Execute { session, .. }
            | Self::Commit { session, .. }
            | Self::Apply { session, .. } => Some(*session.id()),
            Self::RegisterProject { .. } | Self::CreateSession { .. } | Self::AddProfile { .. } => {
                None
            }
        }
    }

    /// The work-item kind this change enqueues, if any.
    pub const fn item_kind(&self) -> Option<ItemKind> {
        match self {
            Self::SendTurn { .. } => Some(ItemKind::Turn),
            Self::Stop { .. } => Some(ItemKind::Stop),
            Self::Execute { .. } => Some(ItemKind::Execute),
            Self::Commit { .. } => Some(ItemKind::Commit),
            Self::Apply { .. } => Some(ItemKind::Apply),
            _ => None,
        }
    }

    /// Whether this change holds a secret, which a cache must never store.
    pub const fn carries_secret(&self) -> bool {
        matches!(
            self,
            Self::AddProfile {
                secret: Some(_),
                ..
            }
        )
    }
}
