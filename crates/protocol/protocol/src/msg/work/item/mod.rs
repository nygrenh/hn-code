//! Per-kind work-item payloads: the body of each `Enqueue*` after
//! `session_id, idempotency_key`, and `WorkItemDetail.payload` by item kind.
use crate::prelude::*;

use id_base::{ProfileId, TurnId};
use serde::{Deserialize, Serialize};

use crate::types::{
    AllowRuleSpecW, AttachmentRefW, Delivery, MAX_ATTACHMENTS, MAX_BRANCH, MAX_PATH, MAX_TITLE,
    MessageContent, Mode, TurnOverrides, WireRuleId,
};
use crate::validate::{BoundReason, bound, count, list, range, text, text_list};

const MAX_RULE_EDITS: usize = 16;
const MAX_ARGV: usize = 64;
const MAX_COMMIT_MESSAGE: usize = 4_096;
const MAX_EXECUTE_TIMEOUT_S: u32 = 1_800;
/// Shortest approval timeout in seconds.
pub const MIN_APPROVAL_TIMEOUT_S: u32 = 30;
/// Longest approval timeout in seconds.
pub const MAX_APPROVAL_TIMEOUT_S: u32 = 86_400;

/// A new user turn.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnItem {
    /// Message content.
    pub content: MessageContent,
    /// Attachments, at most 16.
    pub attachments: Vec<AttachmentRefW>,
    /// Per-turn overrides.
    pub overrides: TurnOverrides,
    /// Next turn or steer.
    pub delivery: Delivery,
}

impl Validate for TurnItem {
    fn validate(&self) -> Result<(), Error> {
        self.content.validate()?;
        list("attachments", &self.attachments, 0, MAX_ATTACHMENTS)
    }
}

/// Regenerates a turn as a sibling branch.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegenerateItem {
    /// The turn to supersede.
    pub turn_id: TurnId,
    /// Per-turn overrides.
    pub overrides: TurnOverrides,
}

/// Edits a turn's message and resends it as a sibling branch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditAndResendItem {
    /// The turn to supersede.
    pub turn_id: TurnId,
    /// New content.
    pub content: MessageContent,
    /// Attachments, at most 16.
    pub attachments: Vec<AttachmentRefW>,
    /// Per-turn overrides.
    pub overrides: TurnOverrides,
}

impl Validate for EditAndResendItem {
    fn validate(&self) -> Result<(), Error> {
        self.content.validate()?;
        list("attachments", &self.attachments, 0, MAX_ATTACHMENTS)
    }
}

/// Switches the active branch.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetActiveBranchItem {
    /// The new leaf.
    pub leaf_turn_id: TurnId,
}

/// How a policy edit changes the default profile. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ProfileChoice {
    /// Unchanged.
    Keep,
    /// Set to this profile.
    Set(ProfileId),
    /// No default profile.
    Clear,
}

/// How a policy edit changes the approval timeout. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TimeoutChoice {
    /// Unchanged.
    Keep,
    /// Time out after 30..86 400 s.
    Set(u32),
    /// Wait indefinitely (S3-2 `None`).
    Unlimited,
}

/// Edits the session policy in the turn lane.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetPolicyItem {
    /// New mode; `None` = unchanged.
    pub mode: Option<Mode>,
    /// Default profile change.
    pub default_profile: ProfileChoice,
    /// Rules to add, at most 16.
    pub add_rules: Vec<AllowRuleSpecW>,
    /// Rules to remove, at most 16.
    pub remove_rules: Vec<WireRuleId>,
    /// Approval timeout change.
    pub approval_timeout: TimeoutChoice,
}

impl Validate for SetPolicyItem {
    fn validate(&self) -> Result<(), Error> {
        list("add_rules", &self.add_rules, 0, MAX_RULE_EDITS)?;
        count("remove_rules", self.remove_rules.len(), 0, MAX_RULE_EDITS)?;
        match self.approval_timeout {
            TimeoutChoice::Set(seconds) => range(
                "approval_timeout",
                seconds,
                MIN_APPROVAL_TIMEOUT_S,
                MAX_APPROVAL_TIMEOUT_S,
            ),
            TimeoutChoice::Keep | TimeoutChoice::Unlimited => Ok(()),
        }
    }
}

/// Runs a command in the worktree (workspace lane; attributed, not mode-gated).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecuteItem {
    /// Command and arguments, 1..64 entries of at most 4096 bytes.
    pub argv: Vec<String>,
    /// Working directory relative to the worktree root.
    pub cwd: String,
    /// Timeout, 1..1800 s.
    pub timeout_s: u32,
}

impl Validate for ExecuteItem {
    fn validate(&self) -> Result<(), Error> {
        text_list("argv", &self.argv, 1, MAX_ARGV, MAX_PATH)?;
        text("cwd", &self.cwd, 0, MAX_PATH)?;
        if self.cwd.starts_with('/') || self.cwd.contains('\0') {
            return Err(bound("cwd", BoundReason::Malformed));
        }
        range("timeout_s", self.timeout_s, 1, MAX_EXECUTE_TIMEOUT_S)
    }
}

/// Commits the worktree.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitItem {
    /// Commit message, 1..4096 bytes.
    pub message: String,
}

impl Validate for CommitItem {
    fn validate(&self) -> Result<(), Error> {
        text("message", &self.message, 1, MAX_COMMIT_MESSAGE)
    }
}

/// Where `EnqueueApply` merges to. Variant order is append-only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ApplyTarget {
    /// The project's default branch.
    DefaultBranch,
    /// A named branch, at most 255 bytes.
    Branch(String),
}

/// Applies the session branch to the repo.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyItem {
    /// Target branch.
    pub target: ApplyTarget,
}

impl Validate for ApplyItem {
    fn validate(&self) -> Result<(), Error> {
        match &self.target {
            ApplyTarget::DefaultBranch => Ok(()),
            ApplyTarget::Branch(branch) => text("target", branch, 1, MAX_BRANCH),
        }
    }
}

/// What `Stop` targets. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum StopScope {
    /// The running turn, if any.
    RunningTurn,
    /// One item.
    Item(id_base::ItemId),
    /// Everything queued or running.
    Everything,
}

/// A stop request as stored on the control lane.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopItem {
    /// Target.
    pub scope: StopScope,
}

/// A rename as stored on the control lane.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetTitleItem {
    /// New title, 1..200 bytes.
    pub title: String,
}

impl Validate for SetTitleItem {
    fn validate(&self) -> Result<(), Error> {
        text("title", &self.title, 1, MAX_TITLE)
    }
}

no_bounds!(RegenerateItem, SetActiveBranchItem, StopItem);
