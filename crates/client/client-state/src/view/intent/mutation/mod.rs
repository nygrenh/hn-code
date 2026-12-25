//! Durable changes.
use crate::prelude::*;

use id_base::{
    ApprovalId, ContextRootId, DeviceId, InviteId, ItemId, MasterId, PlanId, ProfileId, ProjectId,
    RuleId, SessionId, SummaryChoiceId, TurnId,
};

use super::super::catalog::{OpenRouterView, ProfileParams, ProviderView};
use super::super::codes::{ItemKind, Mode, SummaryWriter};
use super::super::plan::PlanAnswer;
#[cfg(doc)]
use super::IntentFailure;

pub use params::{
    AllowRule, ApprovalDecision, ApprovalTimeoutChange, BaseUrlChange, ConflictPolicy,
    ConflictResolution, Delivery, MAX_AUTO_REBASES, ProfileChange, QueueMove, RuleMatcher,
    SecretBytes, SessionDefaults, SessionPolicyChoice, StopRequest, TurnOverrides,
};

mod params;

/// A durable change. Goes through the outbox: keyed, retried with the same key,
/// and sent in intent order per session. A change carrying a secret skips the
/// outbox: it is sent once, never stored and never resent.
///
/// Long `markdown` is uploaded as a session blob first when it would not fit
/// inline in the negotiated codec (S4 R-14).
#[derive(Debug, Eq, PartialEq)]
pub enum Mutation {
    /// Registers a repository as a project.
    RegisterProject {
        /// The master.
        master: MasterId,
        /// Name.
        name: String,
        /// Absolute master-local path.
        repo_path: String,
    },
    /// Renames a project. A stale
    /// `expected_revision` fails with [`IntentFailure::Conflict`]; it is never rebased.
    UpdateProject {
        /// The project.
        project: Q<ProjectId>,
        /// The project revision this edit was made against.
        expected_revision: u32,
        /// New name, 1..128 bytes; `None` keeps it.
        name: Option<String>,
    },
    /// Archives a project whose sessions are all archived.
    ArchiveProject {
        /// The project.
        project: Q<ProjectId>,
    },
    /// Unarchives an archived project. A stale `expected_revision`, or a project
    /// that is not archived, fails with [`IntentFailure::Conflict`]; it is never
    /// rebased. Revision 0 is refused before sending.
    UnarchiveProject {
        /// The project.
        project: Q<ProjectId>,
        /// The project revision this change was made against.
        expected_revision: u32,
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
    /// Archives an idle session.
    ArchiveSession {
        /// The session.
        session: Q<SessionId>,
    },
    /// Unarchives a session.
    UnarchiveSession {
        /// The session.
        session: Q<SessionId>,
    },
    /// Deletes a session with its log and blobs; the project folder stays.
    DeleteSession {
        /// The session.
        session: Q<SessionId>,
    },
    /// Sends a user turn.
    SendTurn {
        /// The session.
        session: Q<SessionId>,
        /// Markdown text, at most 64 MiB.
        markdown: String,
        /// Per-turn overrides.
        overrides: TurnOverrides,
        /// Next turn or steer.
        delivery: Delivery,
    },
    /// Runs a turn again as a sibling branch, with the same user message.
    Regenerate {
        /// The session.
        session: Q<SessionId>,
        /// The turn to supersede.
        turn: TurnId,
        /// Per-turn overrides.
        overrides: TurnOverrides,
    },
    /// Edits a turn's message and resends it as a sibling branch.
    EditAndResend {
        /// The session.
        session: Q<SessionId>,
        /// The turn to supersede.
        turn: TurnId,
        /// New markdown text, at most 64 MiB.
        markdown: String,
        /// Per-turn overrides.
        overrides: TurnOverrides,
    },
    /// Retries a failed, interrupted or stopped item as a new linked item.
    Retry {
        /// The session.
        session: Q<SessionId>,
        /// The item to retry.
        item: ItemId,
        /// New overrides for a turn; `None` keeps the original's.
        overrides: Option<TurnOverrides>,
    },
    /// Switches the shared active branch (turn lane, so later sends follow it).
    SetActiveBranch {
        /// The session.
        session: Q<SessionId>,
        /// The new leaf.
        leaf: TurnId,
    },
    /// Has the session's default model summarise the active branch (turn lane).
    Summarise {
        /// The session.
        session: Q<SessionId>,
        /// What it should pay attention to, 1 to 2048 bytes.
        focus: Option<String>,
    },
    /// Undoes a summary or selects one again (turn lane).
    /// [`SessionView::undo_root`](crate::view::SessionView::undo_root) and
    /// [`SessionView::redo_root`](crate::view::SessionView::redo_root) name the choices.
    SelectContextRoot {
        /// The session.
        session: Q<SessionId>,
        /// The active leaf.
        turn: TurnId,
        /// The root later messages start from; `None` reads the whole branch.
        root: Option<ContextRootId>,
    },
    /// Edits the session policy (turn lane).
    SetPolicy {
        /// The session.
        session: Q<SessionId>,
        /// New mode; `None` keeps it.
        mode: Option<Mode>,
        /// Default profile change.
        default_profile: ProfileChange,
        /// Rules to add, at most 16.
        add_rules: Vec<AllowRule>,
        /// Rules to remove, at most 16.
        remove_rules: Vec<RuleId>,
        /// Approval timeout change.
        approval_timeout: ApprovalTimeoutChange,
    },
    /// Queues title generation in the background lane.
    GenerateTitle {
        /// The session.
        session: Q<SessionId>,
    },
    /// Moves a queued item within its lane.
    MoveQueueItem {
        /// The session.
        session: Q<SessionId>,
        /// The item.
        item: ItemId,
        /// The item revision this edit was made against.
        expected_revision: u32,
        /// Destination.
        to: QueueMove,
    },
    /// Replaces a queued turn's message.
    ReplaceQueueItem {
        /// The session.
        session: Q<SessionId>,
        /// The item.
        item: ItemId,
        /// The item revision this edit was made against.
        expected_revision: u32,
        /// New markdown text, at most 64 MiB.
        markdown: String,
    },
    /// Changes a queued turn's delivery (steer toggle) or overrides.
    SetQueueItemOptions {
        /// The session.
        session: Q<SessionId>,
        /// The item.
        item: ItemId,
        /// The item revision this edit was made against.
        expected_revision: u32,
        /// New delivery; `None` keeps it.
        delivery: Option<Delivery>,
        /// New overrides; `None` keeps them.
        overrides: Option<TurnOverrides>,
    },
    /// Cancels a queued item; a running one needs [`Mutation::Stop`].
    CancelQueueItem {
        /// The session.
        session: Q<SessionId>,
        /// The item.
        item: ItemId,
        /// The item revision this edit was made against; `None` cancels unconditionally.
        expected_revision: Option<u32>,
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
        /// Provider and the settings of its kind.
        provider: ProviderView,
        /// Model.
        model: String,
        /// Custom base URL.
        base_url: Option<String>,
        /// Parameters.
        params: ProfileParams,
        /// API key.
        secret: Option<SecretBytes>,
    },
    /// Edits a model profile; its provider kind is fixed. A stale
    /// `expected_revision` fails with [`IntentFailure::Conflict`]; it is never rebased.
    UpdateProfile {
        /// The master.
        master: MasterId,
        /// The profile.
        profile: ProfileId,
        /// The profile revision this edit was made against.
        expected_revision: u32,
        /// New name; `None` keeps it.
        name: Option<String>,
        /// New model; `None` keeps it.
        model: Option<String>,
        /// Base URL change.
        base_url: BaseUrlChange,
        /// New parameters, replaced whole; `None` keeps them.
        params: Option<ProfileParams>,
        /// New OpenRouter settings, replaced whole; `None` keeps them.
        openrouter: Option<Box<OpenRouterView>>,
    },
    /// Replaces a profile's stored API key. Sent once, never stored or resent.
    SetProfileSecret {
        /// The master.
        master: MasterId,
        /// The profile.
        profile: ProfileId,
        /// The new API key.
        secret: SecretBytes,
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
    /// Answers a plan on the active branch. First writer wins: a late answer fails with
    /// [`IntentFailure::PlanRefused`].
    RespondPlan {
        /// The session.
        session: Q<SessionId>,
        /// The plan.
        plan: PlanId,
        /// The active leaf the user decided on.
        expected_leaf: TurnId,
        /// Accept or reject.
        answer: PlanAnswer,
    },
    /// Chooses which model writes the summary a session waits for. First writer wins: a late
    /// answer fails with [`IntentFailure::ChoiceClosed`].
    RespondSummaryChoice {
        /// The session.
        session: Q<SessionId>,
        /// The question.
        choice: SummaryChoiceId,
        /// The answer.
        writer: SummaryWriter,
    },
    /// Runs a command in the project folder (workspace lane; not mode-gated).
    Execute {
        /// The session.
        session: Q<SessionId>,
        /// Command and arguments, 1..64 entries.
        argv: Vec<String>,
        /// Working directory relative to the project folder.
        cwd: String,
        /// Timeout in seconds, 1..1800.
        timeout_s: u32,
    },
    /// Creates a single-use invite. Its reply carries the code, so it is sent
    /// once and never stored; resend it with [`super::Intent::MutateKeyed`] and
    /// the same key to get the same code while the invite is open.
    CreateInvite {
        /// The master.
        master: MasterId,
        /// Label, at most 64 bytes.
        label: String,
        /// Lifetime in seconds, 60..900.
        ttl_s: u32,
    },
    /// Revokes an open invite; a used or expired one is a no-op.
    RevokeInvite {
        /// The master.
        master: MasterId,
        /// The invite.
        invite: InviteId,
    },
    /// Renames a paired device.
    RenameDevice {
        /// The master.
        master: MasterId,
        /// The device.
        device: DeviceId,
        /// New name, 1..64 bytes.
        name: String,
    },
    /// Revokes a device: its connections end with `revoked`. The master refuses
    /// to revoke its last active device.
    RevokeDevice {
        /// The master.
        master: MasterId,
        /// The device.
        device: DeviceId,
    },
}

/// What a change is scoped to.
#[derive(Clone, Copy)]
enum Scope {
    Master(MasterId),
    Project(Q<ProjectId>),
    Session(Q<SessionId>),
}

/// Which change an outbox row holds.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MutationKind {
    /// [`Mutation::RegisterProject`].
    RegisterProject,
    /// [`Mutation::UpdateProject`].
    UpdateProject,
    /// [`Mutation::ArchiveProject`].
    ArchiveProject,
    /// [`Mutation::UnarchiveProject`].
    UnarchiveProject,
    /// [`Mutation::CreateSession`].
    CreateSession,
    /// [`Mutation::RenameSession`].
    RenameSession,
    /// [`Mutation::ArchiveSession`].
    ArchiveSession,
    /// [`Mutation::UnarchiveSession`].
    UnarchiveSession,
    /// [`Mutation::DeleteSession`].
    DeleteSession,
    /// [`Mutation::SendTurn`].
    SendTurn,
    /// [`Mutation::Regenerate`].
    Regenerate,
    /// [`Mutation::EditAndResend`].
    EditAndResend,
    /// [`Mutation::Retry`].
    Retry,
    /// [`Mutation::SetActiveBranch`].
    SetActiveBranch,
    /// [`Mutation::Summarise`].
    Summarise,
    /// [`Mutation::SelectContextRoot`].
    SelectContextRoot,
    /// [`Mutation::SetPolicy`].
    SetPolicy,
    /// [`Mutation::GenerateTitle`].
    GenerateTitle,
    /// [`Mutation::MoveQueueItem`].
    MoveQueueItem,
    /// [`Mutation::ReplaceQueueItem`].
    ReplaceQueueItem,
    /// [`Mutation::SetQueueItemOptions`].
    SetQueueItemOptions,
    /// [`Mutation::CancelQueueItem`].
    CancelQueueItem,
    /// [`Mutation::Stop`].
    Stop,
    /// [`Mutation::AddProfile`].
    AddProfile,
    /// [`Mutation::UpdateProfile`].
    UpdateProfile,
    /// [`Mutation::SetProfileSecret`].
    SetProfileSecret,
    /// [`Mutation::RespondApproval`].
    RespondApproval,
    /// [`Mutation::RespondPlan`].
    RespondPlan,
    /// [`Mutation::RespondSummaryChoice`].
    RespondSummaryChoice,
    /// [`Mutation::Execute`].
    Execute,
    /// [`Mutation::CreateInvite`].
    CreateInvite,
    /// [`Mutation::RevokeInvite`].
    RevokeInvite,
    /// [`Mutation::RenameDevice`].
    RenameDevice,
    /// [`Mutation::RevokeDevice`].
    RevokeDevice,
}

impl Mutation {
    /// The master this change goes to.
    pub fn master(&self) -> MasterId {
        match self.scope() {
            Scope::Master(master) => master,
            Scope::Project(project) => project.master(),
            Scope::Session(session) => session.master(),
        }
    }

    fn scope(&self) -> Scope {
        match self {
            Self::RegisterProject { master, .. }
            | Self::AddProfile { master, .. }
            | Self::UpdateProfile { master, .. }
            | Self::SetProfileSecret { master, .. }
            | Self::CreateInvite { master, .. }
            | Self::RevokeInvite { master, .. }
            | Self::RenameDevice { master, .. }
            | Self::RevokeDevice { master, .. } => Scope::Master(*master),
            Self::CreateSession { project, .. }
            | Self::UpdateProject { project, .. }
            | Self::ArchiveProject { project }
            | Self::UnarchiveProject { project, .. } => Scope::Project(*project),
            Self::RenameSession { session, .. }
            | Self::ArchiveSession { session }
            | Self::UnarchiveSession { session }
            | Self::DeleteSession { session }
            | Self::SendTurn { session, .. }
            | Self::Regenerate { session, .. }
            | Self::EditAndResend { session, .. }
            | Self::Retry { session, .. }
            | Self::SetActiveBranch { session, .. }
            | Self::Summarise { session, .. }
            | Self::SelectContextRoot { session, .. }
            | Self::SetPolicy { session, .. }
            | Self::GenerateTitle { session }
            | Self::MoveQueueItem { session, .. }
            | Self::ReplaceQueueItem { session, .. }
            | Self::SetQueueItemOptions { session, .. }
            | Self::CancelQueueItem { session, .. }
            | Self::Stop { session, .. }
            | Self::RespondApproval { session, .. }
            | Self::RespondPlan { session, .. }
            | Self::RespondSummaryChoice { session, .. }
            | Self::Execute { session, .. } => Scope::Session(*session),
        }
    }

    /// The session whose submission order this change keeps, if any.
    pub fn session(&self) -> Option<SessionId> {
        match self.scope() {
            Scope::Session(session) => Some(*session.id()),
            Scope::Master(_) | Scope::Project(_) => None,
        }
    }

    /// Which change this is.
    pub const fn kind(&self) -> MutationKind {
        match self {
            Self::RegisterProject { .. } => MutationKind::RegisterProject,
            Self::UpdateProject { .. } => MutationKind::UpdateProject,
            Self::ArchiveProject { .. } => MutationKind::ArchiveProject,
            Self::UnarchiveProject { .. } => MutationKind::UnarchiveProject,
            Self::CreateSession { .. } => MutationKind::CreateSession,
            Self::RenameSession { .. } => MutationKind::RenameSession,
            Self::ArchiveSession { .. } => MutationKind::ArchiveSession,
            Self::UnarchiveSession { .. } => MutationKind::UnarchiveSession,
            Self::DeleteSession { .. } => MutationKind::DeleteSession,
            Self::SendTurn { .. } => MutationKind::SendTurn,
            Self::Regenerate { .. } => MutationKind::Regenerate,
            Self::EditAndResend { .. } => MutationKind::EditAndResend,
            Self::Retry { .. } => MutationKind::Retry,
            Self::SetActiveBranch { .. } => MutationKind::SetActiveBranch,
            Self::Summarise { .. } => MutationKind::Summarise,
            Self::SelectContextRoot { .. } => MutationKind::SelectContextRoot,
            Self::SetPolicy { .. } => MutationKind::SetPolicy,
            Self::GenerateTitle { .. } => MutationKind::GenerateTitle,
            Self::MoveQueueItem { .. } => MutationKind::MoveQueueItem,
            Self::ReplaceQueueItem { .. } => MutationKind::ReplaceQueueItem,
            Self::SetQueueItemOptions { .. } => MutationKind::SetQueueItemOptions,
            Self::CancelQueueItem { .. } => MutationKind::CancelQueueItem,
            Self::Stop { .. } => MutationKind::Stop,
            Self::AddProfile { .. } => MutationKind::AddProfile,
            Self::UpdateProfile { .. } => MutationKind::UpdateProfile,
            Self::SetProfileSecret { .. } => MutationKind::SetProfileSecret,
            Self::RespondApproval { .. } => MutationKind::RespondApproval,
            Self::RespondPlan { .. } => MutationKind::RespondPlan,
            Self::RespondSummaryChoice { .. } => MutationKind::RespondSummaryChoice,
            Self::Execute { .. } => MutationKind::Execute,
            Self::CreateInvite { .. } => MutationKind::CreateInvite,
            Self::RevokeInvite { .. } => MutationKind::RevokeInvite,
            Self::RenameDevice { .. } => MutationKind::RenameDevice,
            Self::RevokeDevice { .. } => MutationKind::RevokeDevice,
        }
    }

    /// The work-item kind this change enqueues, if any. A retry keeps the
    /// original's kind, which only the master knows.
    pub const fn item_kind(&self) -> Option<ItemKind> {
        match self {
            Self::SendTurn { .. } => Some(ItemKind::Turn),
            Self::Regenerate { .. } => Some(ItemKind::Regenerate),
            Self::EditAndResend { .. } => Some(ItemKind::EditAndResend),
            Self::SetActiveBranch { .. } => Some(ItemKind::SetActiveBranch),
            Self::Summarise { .. } => Some(ItemKind::Summarise),
            Self::SelectContextRoot { .. } => Some(ItemKind::SelectContextRoot),
            Self::SetPolicy { .. } => Some(ItemKind::SetPolicy),
            Self::GenerateTitle { .. } => Some(ItemKind::GenerateTitle),
            Self::Stop { .. } => Some(ItemKind::Stop),
            Self::Execute { .. } => Some(ItemKind::Execute),
            Self::RegisterProject { .. }
            | Self::UpdateProject { .. }
            | Self::ArchiveProject { .. }
            | Self::UnarchiveProject { .. }
            | Self::CreateSession { .. }
            | Self::RenameSession { .. }
            | Self::ArchiveSession { .. }
            | Self::UnarchiveSession { .. }
            | Self::DeleteSession { .. }
            | Self::Retry { .. }
            | Self::MoveQueueItem { .. }
            | Self::ReplaceQueueItem { .. }
            | Self::SetQueueItemOptions { .. }
            | Self::CancelQueueItem { .. }
            | Self::AddProfile { .. }
            | Self::UpdateProfile { .. }
            | Self::SetProfileSecret { .. }
            | Self::RespondApproval { .. }
            | Self::RespondPlan { .. }
            | Self::RespondSummaryChoice { .. }
            | Self::CreateInvite { .. }
            | Self::RevokeInvite { .. }
            | Self::RenameDevice { .. }
            | Self::RevokeDevice { .. } => None,
        }
    }

    /// The existing item a queue edit or retry targets.
    pub const fn target_item(&self) -> Option<ItemId> {
        match self {
            Self::MoveQueueItem { item, .. }
            | Self::ReplaceQueueItem { item, .. }
            | Self::SetQueueItemOptions { item, .. }
            | Self::CancelQueueItem { item, .. }
            | Self::Retry { item, .. } => Some(*item),
            Self::RegisterProject { .. }
            | Self::UpdateProject { .. }
            | Self::ArchiveProject { .. }
            | Self::UnarchiveProject { .. }
            | Self::CreateSession { .. }
            | Self::RenameSession { .. }
            | Self::ArchiveSession { .. }
            | Self::UnarchiveSession { .. }
            | Self::DeleteSession { .. }
            | Self::SendTurn { .. }
            | Self::Regenerate { .. }
            | Self::EditAndResend { .. }
            | Self::SetActiveBranch { .. }
            | Self::Summarise { .. }
            | Self::SelectContextRoot { .. }
            | Self::SetPolicy { .. }
            | Self::GenerateTitle { .. }
            | Self::Stop { .. }
            | Self::AddProfile { .. }
            | Self::UpdateProfile { .. }
            | Self::SetProfileSecret { .. }
            | Self::RespondApproval { .. }
            | Self::RespondPlan { .. }
            | Self::RespondSummaryChoice { .. }
            | Self::Execute { .. }
            | Self::CreateInvite { .. }
            | Self::RevokeInvite { .. }
            | Self::RenameDevice { .. }
            | Self::RevokeDevice { .. } => None,
        }
    }

    /// The item revision this change depends on; a newer one is a conflict.
    pub const fn expected_revision(&self) -> Option<u32> {
        match self {
            Self::MoveQueueItem {
                expected_revision, ..
            }
            | Self::ReplaceQueueItem {
                expected_revision, ..
            }
            | Self::SetQueueItemOptions {
                expected_revision, ..
            } => Some(*expected_revision),
            Self::CancelQueueItem {
                expected_revision, ..
            } => *expected_revision,
            Self::RegisterProject { .. }
            | Self::UpdateProject { .. }
            | Self::ArchiveProject { .. }
            | Self::UnarchiveProject { .. }
            | Self::CreateSession { .. }
            | Self::RenameSession { .. }
            | Self::ArchiveSession { .. }
            | Self::UnarchiveSession { .. }
            | Self::DeleteSession { .. }
            | Self::SendTurn { .. }
            | Self::Regenerate { .. }
            | Self::EditAndResend { .. }
            | Self::Retry { .. }
            | Self::SetActiveBranch { .. }
            | Self::Summarise { .. }
            | Self::SelectContextRoot { .. }
            | Self::SetPolicy { .. }
            | Self::GenerateTitle { .. }
            | Self::Stop { .. }
            | Self::AddProfile { .. }
            | Self::UpdateProfile { .. }
            | Self::SetProfileSecret { .. }
            | Self::RespondApproval { .. }
            | Self::RespondPlan { .. }
            | Self::RespondSummaryChoice { .. }
            | Self::Execute { .. }
            | Self::CreateInvite { .. }
            | Self::RevokeInvite { .. }
            | Self::RenameDevice { .. }
            | Self::RevokeDevice { .. } => None,
        }
    }

    /// Re-targets a revision-checked edit at `revision`.
    pub(crate) fn rebase(&mut self, revision: u32) {
        match self {
            Self::MoveQueueItem {
                expected_revision, ..
            }
            | Self::ReplaceQueueItem {
                expected_revision, ..
            }
            | Self::SetQueueItemOptions {
                expected_revision, ..
            } => *expected_revision = revision,
            Self::CancelQueueItem {
                expected_revision: Some(expected),
                ..
            } => *expected = revision,
            Self::RegisterProject { .. }
            | Self::UpdateProject { .. }
            | Self::ArchiveProject { .. }
            | Self::UnarchiveProject { .. }
            | Self::CreateSession { .. }
            | Self::RenameSession { .. }
            | Self::ArchiveSession { .. }
            | Self::UnarchiveSession { .. }
            | Self::DeleteSession { .. }
            | Self::SendTurn { .. }
            | Self::Regenerate { .. }
            | Self::EditAndResend { .. }
            | Self::Retry { .. }
            | Self::SetActiveBranch { .. }
            | Self::Summarise { .. }
            | Self::SelectContextRoot { .. }
            | Self::SetPolicy { .. }
            | Self::GenerateTitle { .. }
            | Self::Stop { .. }
            | Self::AddProfile { .. }
            | Self::UpdateProfile { .. }
            | Self::SetProfileSecret { .. }
            | Self::RespondApproval { .. }
            | Self::RespondPlan { .. }
            | Self::RespondSummaryChoice { .. }
            | Self::Execute { .. }
            | Self::CreateInvite { .. }
            | Self::RevokeInvite { .. }
            | Self::RenameDevice { .. }
            | Self::RevokeDevice { .. }
            | Self::CancelQueueItem {
                expected_revision: None,
                ..
            } => {}
        }
    }

    /// User text that may need an upload.
    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::SendTurn { markdown, .. }
            | Self::EditAndResend { markdown, .. }
            | Self::ReplaceQueueItem { markdown, .. } => Some(markdown),
            Self::RegisterProject { .. }
            | Self::UpdateProject { .. }
            | Self::ArchiveProject { .. }
            | Self::UnarchiveProject { .. }
            | Self::CreateSession { .. }
            | Self::RenameSession { .. }
            | Self::ArchiveSession { .. }
            | Self::UnarchiveSession { .. }
            | Self::DeleteSession { .. }
            | Self::Regenerate { .. }
            | Self::Retry { .. }
            | Self::SetActiveBranch { .. }
            | Self::Summarise { .. }
            | Self::SelectContextRoot { .. }
            | Self::SetPolicy { .. }
            | Self::GenerateTitle { .. }
            | Self::MoveQueueItem { .. }
            | Self::SetQueueItemOptions { .. }
            | Self::CancelQueueItem { .. }
            | Self::Stop { .. }
            | Self::AddProfile { .. }
            | Self::UpdateProfile { .. }
            | Self::SetProfileSecret { .. }
            | Self::RespondApproval { .. }
            | Self::RespondPlan { .. }
            | Self::RespondSummaryChoice { .. }
            | Self::Execute { .. }
            | Self::CreateInvite { .. }
            | Self::RevokeInvite { .. }
            | Self::RenameDevice { .. }
            | Self::RevokeDevice { .. } => None,
        }
    }

    /// Whether this change holds a secret, which never enters the outbox or a cache.
    pub const fn carries_secret(&self) -> bool {
        matches!(
            self,
            Self::AddProfile {
                secret: Some(_),
                ..
            } | Self::SetProfileSecret { .. }
        )
    }

    /// Whether the change or its reply carries a secret: sent once, never queued.
    pub(crate) const fn sent_once(&self) -> bool {
        self.carries_secret() || matches!(self, Self::CreateInvite { .. })
    }

    /// Whether the outbox may write it to the device store (S3-3 §9.3): never a
    /// profile change, which may carry a secret, nor one that is sent once.
    pub(crate) const fn storable(&self) -> bool {
        !self.sent_once() && !matches!(self, Self::AddProfile { .. } | Self::UpdateProfile { .. })
    }
}
