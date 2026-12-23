//! Parameters of durable changes.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::fmt;

use id_base::{ItemId, ProfileId};
use protocol::WriteOnlySecret;

use super::super::super::codes::{Mode, Permission, ToolEffect};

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
    /// Mode; `None` takes the master's saved default.
    pub mode: Option<Mode>,
    /// Default model profile; `None` takes the master's saved default.
    pub default_profile: Option<ProfileId>,
}

/// The master's saved defaults for new sessions. Reads never ask, and commands are
/// not sandboxed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionDefaults {
    /// Mode of a new session.
    pub mode: Mode,
    /// Model profile of a new session.
    pub default_profile: Option<ProfileId>,
    /// Editing project files.
    pub edit: Permission,
    /// Running commands.
    pub run_commands: Permission,
}

impl SessionDefaults {
    /// What a new session may do without asking under these defaults.
    pub const fn permissions(&self) -> crate::view::SessionPermissions {
        crate::view::SessionPermissions {
            edit: self.edit,
            run_commands: self.run_commands,
            other_rules: false,
        }
    }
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

/// A session allow-rule to add with an approval (`remember`) or a policy edit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowRule {
    /// Tool name, or `*` for any tool.
    pub tool: String,
    /// Effect the rule allows.
    pub effect: ToolEffect,
    /// How it matches arguments.
    pub matcher: RuleMatcher,
    /// The captured command environment a command rule is bound to.
    pub environment: Option<event_records::re_exports::EnvironmentIdentity>,
}

/// Where a queued item moves within its lane.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum QueueMove {
    /// First in the lane.
    Head,
    /// Last in the lane.
    Tail,
    /// Just before another item of the same lane.
    Before(ItemId),
    /// Just after another item of the same lane.
    After(ItemId),
}

/// How a policy edit changes the default model profile.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ProfileChange {
    /// Unchanged.
    #[default]
    Keep,
    /// Use this profile.
    Set(ProfileId),
    /// No default profile.
    Clear,
}

/// How a profile edit changes the custom base URL.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub enum BaseUrlChange {
    /// Unchanged.
    #[default]
    Keep,
    /// Use this URL.
    Set(String),
    /// Use the provider default.
    Clear,
}

/// How a policy edit changes the approval timeout.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ApprovalTimeoutChange {
    /// Unchanged.
    #[default]
    Keep,
    /// Time out after this many seconds, 30..86 400.
    Seconds(u32),
    /// Wait indefinitely.
    Unlimited,
}

/// What to do with a change whose revision precondition lost a race.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConflictResolution {
    /// Re-issue it against the item's current revision, with a new key.
    Rebase,
    /// Drop it.
    Discard,
}

/// How the core treats a revision conflict before the embedder decides.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ConflictPolicy {
    /// Hold the change and report [`IntentStatus::Conflict`]; the embedder
    /// answers with [`Intent::ResolveConflict`].
    ///
    /// [`IntentStatus::Conflict`]: crate::view::IntentStatus::Conflict
    /// [`Intent::ResolveConflict`]: crate::view::Intent::ResolveConflict
    #[default]
    Ask,
    /// Rebase at once, at most [`MAX_AUTO_REBASES`] times per change, then ask.
    Rebase,
    /// Drop the change at once; it fails with `Conflict`.
    Discard,
}

/// Automatic rebases one change may take under [`ConflictPolicy::Rebase`].
pub const MAX_AUTO_REBASES: u32 = 3;
