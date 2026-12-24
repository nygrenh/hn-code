//! Projects, sessions, profiles and work items as the UI sees them.
use crate::prelude::*;

use event_records::re_exports::BlobDigest;
use id_base::{
    ApprovalId, ItemId, MasterId, ProfileId, ProjectId, RuleId, SessionId, ToolCallId, TurnId,
};
use integrity_base::EnvironmentIdentity;
use time_base::Timestamp;

use super::codes::{
    ApprovalOutcome, ApprovalState, Effects, FailureClass, ItemKind, ItemState, LaneKind, Mode,
    Permission, ProviderKind, SessionStatus, TitleSource, ToolEffect,
};
use super::environment::EnvironmentSummaryView;
use super::intent::{Delivery, RuleMatcher, TurnOverrides};
use super::session::{Actor, BlobRefView};
use super::tool::DiffSummaryView;

pub use profile::{
    ContextWindow, ModelServerSettings, ModelServerView, ModelTarget, OpenRouterView,
    ProfileParams, ProfileView, ProviderView, ReasoningChoice,
};

mod profile;

/// A registered project.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectView {
    /// The project.
    pub id: Q<ProjectId>,
    /// Name.
    pub name: String,
    /// Master-local repository path.
    pub repo_path: String,
    /// Whether it is archived.
    pub archived: bool,
    /// Who registered it.
    pub created_by: Actor,
    /// When.
    pub created_at: Timestamp,
    /// Revision for edit preconditions.
    pub revision: u32,
    /// Its captured command environment; `None` when nothing is configured.
    pub environment: Option<EnvironmentSummaryView>,
}

/// One row of the session list.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionRow {
    /// The session.
    pub id: Q<SessionId>,
    /// Its project.
    pub project: ProjectId,
    /// Title.
    pub title: String,
    /// Where the title came from.
    pub title_source: TitleSource,
    /// Core-derived status.
    pub status: SessionStatus,
    /// Whether it is archived.
    pub archived: bool,
    /// Whether its actor could not open.
    pub unavailable: bool,
    /// Last activity.
    pub last_activity: Timestamp,
    /// Head event sequence.
    pub head_seq: u64,
    /// Queued items.
    pub queued: u16,
    /// Pending approvals.
    pub pending_approvals: u32,
    pub oldest_approval: Option<ApprovalId>,
    /// Who created it.
    pub created_by: Actor,
    /// When.
    pub created_at: Timestamp,
}

impl SessionRow {
    /// Whether this other session is at work in the folder of `session`.
    pub fn works_beside(&self, session: &Self) -> bool {
        self.id != session.id
            && self.id.master() == session.id.master()
            && self.project == session.project
            && matches!(
                self.status,
                SessionStatus::Running | SessionStatus::AwaitingApproval
            )
    }
}

/// The session list of one master: grouped by project at the UI's discretion.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionListView {
    /// Projects by name.
    pub projects: Vec<ProjectView>,
    /// Sessions, newest activity first.
    pub sessions: Vec<SessionRow>,
    /// Whether the first snapshot has arrived, or cached rows were loaded.
    pub loaded: bool,
    /// Whether the rows are the master's or the offline cache's.
    pub source: ViewSource,
}

/// Where a view's rows come from.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ViewSource {
    /// The master's feed: current while connected.
    #[default]
    Master,
    /// The local cache: offline, possibly stale until the feed confirms it.
    Cache,
}

impl SessionListView {
    /// The sessions of one project, newest activity first.
    pub fn sessions_in(&self, project: ProjectId) -> impl Iterator<Item = &SessionRow> {
        self.sessions
            .iter()
            .filter(move |session| session.project == project)
    }

    /// Whether a session other than `session` is at work in the same project folder.
    pub fn folder_shared(&self, session: &Q<SessionId>) -> bool {
        self.sessions
            .iter()
            .find(|row| row.id == *session)
            .is_some_and(|own| self.sessions.iter().any(|other| other.works_beside(own)))
    }
}

/// One session in detail.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionDetailView {
    /// Summary.
    pub row: SessionRow,
    /// Mode.
    pub mode: Mode,
    /// Default model profile.
    pub default_profile: Option<ProfileId>,
    /// Active branch leaf.
    pub active_leaf: Option<TurnId>,
    /// Time allowed for approval answers. `None` means the session waits indefinitely.
    pub approval_timeout: Option<std::time::Duration>,
    /// Live allow-rules of the session policy.
    pub allow_rules: Vec<SessionRuleView>,
    /// How full the model's context is; `None` when the master could not measure it.
    pub context: Option<super::ContextUsage>,
    /// Absolute path of the scratch folder on the master, when it can be told.
    pub scratch_root: Option<std::sync::Arc<str>>,
}

/// What a session may do without asking, from its live rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionPermissions {
    /// Editing project files, for any file.
    pub edit: Permission,
    /// Running commands, any command.
    pub run_commands: Permission,
    /// Whether narrower rules allow some other actions.
    pub other_rules: bool,
}

impl SessionPermissions {
    /// What `rules` let a session do without asking while commands use the environment
    /// `active`; `None` is the baseline.
    pub fn of(rules: &[SessionRuleView], active: Option<EnvironmentIdentity>) -> Self {
        let live = || rules.iter().filter(|rule| rule.applies_in(active));
        let whole =
            |rule: &SessionRuleView| rule.tool == "*" && rule.matcher == Some(RuleMatcher::Any);
        let covers = |effect: ToolEffect| live().any(|rule| rule.effect == effect && whole(rule));
        let permission = |effect| {
            if covers(effect) {
                Permission::Allow
            } else {
                Permission::Ask
            }
        };
        Self {
            edit: permission(ToolEffect::WriteWorkspace),
            run_commands: permission(ToolEffect::RunProcess),
            other_rules: live().any(|rule| {
                !(whole(rule)
                    && matches!(
                        rule.effect,
                        ToolEffect::WriteWorkspace | ToolEffect::RunProcess
                    ))
            }),
        }
    }
}

impl SessionDetailView {
    /// What the session's rules let it do without asking while commands use the
    /// environment `active`; `None` is the baseline.
    pub fn permissions(&self, active: Option<EnvironmentIdentity>) -> SessionPermissions {
        SessionPermissions::of(&self.allow_rules, active)
    }
}

impl SessionRuleView {
    /// Whether it can match while commands use the environment `active`. A command rule
    /// holds for exactly the environment it was made in.
    pub fn applies_in(&self, active: Option<EnvironmentIdentity>) -> bool {
        self.effect != ToolEffect::RunProcess || self.environment == active
    }
}

/// A live allow-rule of a session policy.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionRuleView {
    /// The rule's identity in the session policy.
    pub id: RuleId,
    /// Tool name, or `*` for any tool.
    pub tool: String,
    /// Effect the rule allows.
    pub effect: ToolEffect,
    /// How it matches arguments; `None` for a matcher this client does not know.
    pub matcher: Option<RuleMatcher>,
    /// The captured command environment a command rule is bound to; `None` for the baseline.
    pub environment: Option<EnvironmentIdentity>,
}

/// A work item as a reply reports it. Queue lanes build on this row in P5.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkItemView {
    /// The item.
    pub id: Q<ItemId>,
    /// Lane kind.
    pub lane: LaneKind,
    /// Lane key.
    pub lane_key: Option<String>,
    /// Item kind.
    pub kind: ItemKind,
    /// Position within the lane.
    pub position: u32,
    /// State.
    pub state: ItemState,
    /// Failure class of a failed item.
    pub failure_class: Option<FailureClass>,
    /// For an interruption: whether effects may have happened.
    pub effects: Option<Effects>,
    /// Sanitised outcome message.
    pub outcome_message: Option<String>,
    /// Who stopped or cancelled it.
    pub ended_by: Option<Actor>,
    /// Revision for edit preconditions.
    pub revision: u32,
    /// Delivery of a turn item.
    pub delivery: Option<Delivery>,
    /// Overrides of a turn item.
    pub overrides: Option<TurnOverrides>,
    /// Preview.
    pub preview: String,
    /// The turn it ran as.
    pub turn: Option<TurnId>,
    /// The item it retries.
    pub retry_of: Option<ItemId>,
    /// Who submitted it.
    pub submitted_by: Actor,
    /// When.
    pub submitted_at: Timestamp,
    /// Who last edited it.
    pub last_edited_by: Option<Actor>,
    /// Last change.
    pub updated_at: Timestamp,
}

/// One item a stop reached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StopTargetView {
    /// The item.
    pub item: ItemId,
    /// Its state after the stop record.
    pub state: ItemState,
}

/// A stop the master accepted; the outcome arrives through durable events.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StopAcceptedView {
    /// The control-lane stop item.
    pub stop_item: ItemId,
    /// Items it reached.
    pub targets: Vec<StopTargetView>,
}

/// A tool the master offers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolView {
    /// Name.
    pub name: String,
    /// Declared effects.
    pub effects: Vec<ToolEffect>,
    /// Description.
    pub description: String,
}

/// What a master says about itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MasterInfoView {
    /// The master.
    pub id: MasterId,
    /// Display name.
    pub name: String,
    /// Provider kinds as `(kind, label)`.
    pub provider_kinds: Vec<(ProviderKind, String)>,
    /// Supported modes.
    pub modes: Vec<Mode>,
    /// Offered tools.
    pub tools: Vec<ToolView>,
}

/// The master accepted this client's approval answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApprovalRespondedView {
    /// The approval.
    pub approval: ApprovalId,
    /// Approved or denied.
    pub outcome: ApprovalOutcome,
    /// The responder: this device.
    pub by: Actor,
    /// Sequence of the `ApprovalResolved` event.
    pub resolved_seq: u64,
}

/// One approval of a listing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalSummaryView {
    /// The session.
    pub session: Q<SessionId>,
    /// The approval.
    pub approval: ApprovalId,
    /// The turn.
    pub turn: TurnId,
    /// The tool call.
    pub call: ToolCallId,
    /// Tool name.
    pub tool: String,
    /// Declared effects.
    pub effects: Vec<ToolEffect>,
    /// Argument preview.
    pub args_preview: String,
    /// Full arguments when they did not fit inline.
    pub args: Option<BlobRefView>,
    pub args_digest: BlobDigest,
    pub args_size: u64,
    /// The captured command environment it would run in; `None` for the baseline.
    pub environment: Option<EnvironmentIdentity>,
    pub remember_scopes: Vec<super::intent::AllowRule>,
    /// Sequence of the request, the listing order.
    pub requested_seq: u64,
    /// When it was requested.
    pub requested_at: Timestamp,
    /// State.
    pub state: ApprovalState,
    /// Who resolved it.
    pub by: Option<Actor>,
    /// What the call would change, when that is known and not too large.
    pub proposed_diff: Option<DiffSummaryView>,
}

/// One chunk of a blob. The caller verifies the digest over the whole blob.
#[derive(Clone, Eq, PartialEq)]
pub struct BlobChunkView {
    /// The blob.
    pub digest: BlobDigest,
    /// Offset of `data`.
    pub offset: u64,
    /// Total blob size.
    pub total_size: u64,
    /// The bytes.
    pub data: Vec<u8>,
    /// Whether this is the last chunk.
    pub last: bool,
}

impl std::fmt::Debug for BlobChunkView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BlobChunkView")
            .field("digest", &self.digest)
            .field("offset", &self.offset)
            .field("total_size", &self.total_size)
            .field("len", &self.data.len())
            .field("last", &self.last)
            .finish()
    }
}
