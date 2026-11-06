//! Session catalog kinds (0x020A-0x021C).
use crate::prelude::*;

use id_base::{IdempotencyKey, ProfileId, ProjectId, SessionId, TurnId};
use serde::{Deserialize, Serialize};

use super::SessionSummary;
use crate::types::{
    AllowRuleW, Archived, MAX_BRANCH, MAX_TITLE, Mode, PageToken, Replayed, WireEventHash,
};
use crate::validate::{list, range, text};

const MAX_SESSION_PAGE: u16 = 200;
const MAX_SEARCH_LIMIT: u16 = 100;
const MAX_ALLOW_RULES: usize = 128;
const MAX_REVISION_TEXT: usize = 64;

/// Answer to session mutations (0x020A).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionUpdated {
    /// The session after the change.
    pub session: SessionSummary,
    /// Replay marker.
    pub replayed: Replayed,
}

impl Validate for SessionUpdated {
    fn validate(&self) -> Result<(), Error> {
        self.session.validate()
    }
}

/// Renames a session; session-scope idempotency (0x020B).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameSession {
    /// The session.
    pub session_id: SessionId,
    /// New title, 1..200 bytes.
    pub title: String,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

impl Validate for RenameSession {
    fn validate(&self) -> Result<(), Error> {
        text("title", &self.title, 1, MAX_TITLE)
    }
}

/// Session id plus idempotency key: archive, unarchive, delete.
macro_rules! session_mutation {
    ($($(#[$meta:meta])* $name:ident),+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            /// The session.
            pub session_id: SessionId,
            /// Idempotency key.
            pub idempotency_key: IdempotencyKey,
        }
    )+};
}

session_mutation!(
    /// Archives an idle session (0x020D).
    ArchiveSession,
    /// Unarchives a session (0x020F).
    UnarchiveSession,
    /// Deletes a session; refused while running, stopping or awaiting approval (0x0211).
    DeleteSession
);

/// Answer to `DeleteSession` (0x0212).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionDeleted {
    /// The session.
    pub session_id: SessionId,
    /// Replay marker.
    pub replayed: Replayed,
}

/// Lists sessions by last activity, newest first (0x0213).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListSessions {
    /// Restrict to one project.
    pub project_id: Option<ProjectId>,
    /// Whether archived sessions are included.
    pub include_archived: Archived,
    /// Continuation token.
    pub after: Option<PageToken>,
    /// Page size, 1..200.
    pub limit: u16,
}

impl Validate for ListSessions {
    fn validate(&self) -> Result<(), Error> {
        self.after.validate()?;
        range("limit", self.limit, 1, MAX_SESSION_PAGE)
    }
}

/// One page of sessions, packed to `max_body` (0x0214).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPage {
    /// At most 200 sessions.
    pub sessions: Vec<SessionSummary>,
    /// Continuation token; `None` on the last page.
    pub next: Option<PageToken>,
}

impl Validate for SessionPage {
    fn validate(&self) -> Result<(), Error> {
        list("sessions", &self.sessions, 0, usize::from(MAX_SESSION_PAGE))?;
        self.next.validate()
    }
}

/// Title search (0x0215).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchSessions {
    /// Query, 1..200 bytes.
    pub query: String,
    /// Restrict to one project.
    pub project_id: Option<ProjectId>,
    /// Whether archived sessions are included.
    pub include_archived: Archived,
    /// Result count, 1..100.
    pub limit: u16,
}

impl Validate for SearchSessions {
    fn validate(&self) -> Result<(), Error> {
        text("query", &self.query, 1, MAX_TITLE)?;
        range("limit", self.limit, 1, MAX_SEARCH_LIMIT)
    }
}

/// Session id only: get, reopen, policy read.
macro_rules! session_read {
    ($($(#[$meta:meta])* $name:ident),+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            /// The session.
            pub session_id: SessionId,
        }
    )+};
}

session_read!(
    /// Reads one session (0x0217).
    GetSession,
    /// Restarts an unavailable session actor; idempotent by nature (0x0219).
    ReopenSession,
    /// Reads the session policy (0x021B).
    GetSessionPolicy
);

/// A session's worktree.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeInfoW {
    /// Branch, at most 255 bytes.
    pub branch: String,
    /// Base revision, at most 64 bytes.
    pub base_revision: String,
}

impl Validate for WorktreeInfoW {
    fn validate(&self) -> Result<(), Error> {
        text("worktree.branch", &self.branch, 0, MAX_BRANCH)?;
        text(
            "worktree.base_revision",
            &self.base_revision,
            0,
            MAX_REVISION_TEXT,
        )
    }
}

/// A session policy as of an event sequence.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPolicyW {
    /// Mode.
    pub mode: Mode,
    /// Default model profile.
    pub default_profile: Option<ProfileId>,
    /// Allow-rules, at most 128.
    pub allow_rules: Vec<AllowRuleW>,
    /// Approval timeout; `None` = wait indefinitely.
    pub approval_timeout_s: Option<u32>,
    /// Event sequence this policy reflects.
    pub as_of_seq: u64,
}

impl Validate for SessionPolicyW {
    fn validate(&self) -> Result<(), Error> {
        list("allow_rules", &self.allow_rules, 0, MAX_ALLOW_RULES)
    }
}

/// One session in detail (0x0218).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionDetail {
    /// Summary.
    pub session: SessionSummary,
    /// Head event hash.
    pub head_hash: Option<WireEventHash>,
    /// Active branch leaf.
    pub active_leaf: Option<TurnId>,
    /// Policy.
    pub policy: SessionPolicyW,
    /// Worktree, once created.
    pub worktree: Option<WorktreeInfoW>,
}

impl Validate for SessionDetail {
    fn validate(&self) -> Result<(), Error> {
        self.session.validate()?;
        self.policy.validate()?;
        self.worktree.validate()
    }
}

/// Answer to `GetSessionPolicy` (0x021C).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPolicyInfo {
    /// The policy.
    pub policy: SessionPolicyW,
}

impl Validate for SessionPolicyInfo {
    fn validate(&self) -> Result<(), Error> {
        self.policy.validate()
    }
}

no_bounds!(
    ArchiveSession,
    UnarchiveSession,
    DeleteSession,
    SessionDeleted,
    GetSession,
    ReopenSession,
    GetSessionPolicy,
);

wire_body! {
    SessionUpdated => SESSION_UPDATED,
    RenameSession => RENAME_SESSION,
    ArchiveSession => ARCHIVE_SESSION,
    UnarchiveSession => UNARCHIVE_SESSION,
    DeleteSession => DELETE_SESSION,
    SessionDeleted => SESSION_DELETED,
    ListSessions => LIST_SESSIONS,
    SessionPage => SESSION_PAGE,
    SearchSessions => SEARCH_SESSIONS,
    GetSession => GET_SESSION,
    SessionDetail => SESSION_DETAIL,
    ReopenSession => REOPEN_SESSION,
    GetSessionPolicy => GET_SESSION_POLICY,
    SessionPolicyInfo => SESSION_POLICY_INFO,
}
