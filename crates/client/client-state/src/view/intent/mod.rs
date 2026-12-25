//! What a UI asks for and how the answer comes back.
use crate::prelude::*;

use std::fmt;

use event_records::re_exports::BlobDigest;
use id_base::{IdempotencyKey, ItemId, MasterId, ProfileId, ProjectId, SessionId, SummaryChoiceId};

use super::catalog::ModelServerView;
use super::connection::PairingTicket;
use super::environment::EnvironmentChange;
use super::models::ModelsQuery;

pub use mutation::{
    AllowRule, ApprovalDecision, ApprovalTimeoutChange, BaseUrlChange, ConflictPolicy,
    ConflictResolution, Delivery, MAX_AUTO_REBASES, Mutation, MutationKind, ProfileChange,
    QueueMove, RuleMatcher, SecretBytes, SessionDefaults, SessionPolicyChoice, StopRequest,
    TurnOverrides,
};
pub use outcome::{
    FolderProblem, IntentFailure, IntentReply, IntentStatus, OutboxPersistence, OutboxRow,
    OutboxState, PreconditionView, Replayed, RpcFailure, RpcFailureDetail, SendPreview,
    UploadProgress,
};

mod mutation;
mod outcome;

/// A caller-chosen id tying an intent to its status events.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct IntentId(u64);

impl IntentId {
    /// Wraps a caller-chosen number.
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The number.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Whether listings include archived rows.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IncludeArchived {
    /// Active rows only.
    No,
    /// Archived rows too.
    Yes,
}

/// An opaque continuation token of a paged listing.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PageCursor(pub(crate) Vec<u8>);

/// A read. Not retried: while disconnected it fails with
/// [`IntentFailure::NotConnected`], and the caller decides.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ReadRequest {
    /// Lists projects.
    ListProjects {
        /// The master.
        master: MasterId,
        /// Whether archived projects are included.
        include_archived: IncludeArchived,
    },
    /// Lists sessions by last activity.
    ListSessions {
        /// The master.
        master: MasterId,
        /// Restrict to one project.
        project: Option<ProjectId>,
        /// Whether archived sessions are included.
        include_archived: IncludeArchived,
        /// Continuation of an earlier page.
        after: Option<PageCursor>,
        /// Page size, 1..200.
        limit: u16,
    },
    /// Reads one session.
    GetSession(Q<SessionId>),
    /// Lists model profiles.
    ListProfiles(MasterId),
    /// Reads the saved session defaults; answered with [`IntentReply::SessionDefaults`].
    GetSessionDefaults(MasterId),
    /// Reads a project's command environment; answered with
    /// [`IntentReply::ProjectEnvironment`].
    GetProjectEnvironment(Q<ProjectId>),
    /// Reads what a capture would use, without running the project's code; answered
    /// with [`IntentReply::EnvironmentSource`].
    InspectEnvironment(Q<ProjectId>),
    /// Lists the master's paired devices, revoked ones included.
    ListDevices(MasterId),
    /// Lists the master's invites, without their codes.
    ListInvites(MasterId),
    /// Reads what the master offers.
    GetMasterInfo(MasterId),
    /// Reads one page of a provider's model catalogue; answered with
    /// [`IntentReply::Models`].
    ListModels(MasterId, ModelsQuery),
    /// Lists models through a saved profile; answered with [`IntentReply::LocalModels`].
    ListLocalModels(MasterId, ProfileId),
    /// Reads one chunk of a blob.
    ReadBlob {
        /// The session that references it.
        session: Q<SessionId>,
        /// The blob.
        digest: BlobDigest,
        /// Start offset.
        offset: u64,
        /// Length; at most the master's chunk limit.
        len: u32,
    },
    /// Lists one folder of a session's scratch folder; answered with
    /// [`IntentReply::ScratchPage`]. A session without one lists as empty.
    ListScratch {
        /// The session.
        session: Q<SessionId>,
        /// The folder, with `/` between names; empty for the scratch folder itself.
        path: String,
        /// Continuation of an earlier page.
        after: Option<crate::view::ScratchCursor>,
        /// Most entries, 1..=[`crate::view::MAX_SCRATCH_ENTRIES`].
        limit: u16,
    },
    /// Reads one part of a scratch file; [`crate::view::ScratchFile`] makes these.
    ReadScratch {
        /// The session.
        session: Q<SessionId>,
        /// The file, with `/` between names.
        path: String,
        /// Start offset.
        offset: u64,
        /// Length; at most the master's chunk limit.
        len: u32,
        /// The version that earlier parts came from; required beyond offset 0.
        stamp: Option<crate::view::ScratchStamp>,
    },
    /// Reads the question which model writes a summary, with what each answer means now;
    /// answered with [`IntentReply::SummaryChoice`].
    ReadSummaryChoice {
        /// The session.
        session: Q<SessionId>,
        /// The question.
        choice: SummaryChoiceId,
    },
    /// Reads a bounded page of a script's children.
    ReadChildren {
        session: Q<SessionId>,
        parent: id_base::ToolCallId,
        cursor: Option<crate::view::ChildCursor>,
        byte_limit: u32,
    },
    /// Reads a bounded page of model-origin scripts.
    ReadScripts {
        session: Q<SessionId>,
        turn: id_base::TurnId,
        cursor: Option<crate::view::ScriptCursor>,
        byte_limit: u32,
    },
    /// Reads a range of exact committed argument bytes.
    ReadToolArgs {
        session: Q<SessionId>,
        of: crate::view::ToolArgsOf,
        offset: u64,
        len: u32,
    },
    /// Searches session titles.
    SearchSessions {
        /// The master.
        master: MasterId,
        /// Query, 1..200 bytes.
        query: String,
        /// Restrict to one project.
        project: Option<ProjectId>,
        /// Whether archived sessions are included.
        include_archived: IncludeArchived,
        /// Result count, 1..100.
        limit: u16,
    },
    /// Reads a session's queue once, for scripting; follow it with
    /// [`Intent::OpenQueue`] instead.
    ListQueue {
        /// The session.
        session: Q<SessionId>,
        /// Recent terminal items to include, 0..64.
        include_terminal: u16,
    },
    /// Reads one work item with its whole message, which a queue row only
    /// previews; answered with [`IntentReply::WorkItem`].
    GetWorkItem {
        /// The session.
        session: Q<SessionId>,
        /// The item.
        item: ItemId,
    },
    /// Lists approvals, for scripting and for sessions not opened.
    ListApprovals {
        /// The master.
        master: MasterId,
        /// One session; `None` lists pending approvals of every session.
        session: Option<SessionId>,
        /// Which approvals.
        filter: ApprovalFilter,
        /// Continues one session's listing below this `requested_seq`.
        before: Option<u64>,
        /// Result count, 1..64.
        limit: u16,
    },
}

/// Which approvals a listing returns.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ApprovalFilter {
    /// Pending only.
    Pending,
    /// Pending and recently resolved.
    Recent,
}

impl ReadRequest {
    /// The master this read goes to.
    pub const fn master(&self) -> MasterId {
        match self {
            Self::ListProjects { master, .. }
            | Self::ListSessions { master, .. }
            | Self::SearchSessions { master, .. }
            | Self::ListApprovals { master, .. } => *master,
            Self::ListProfiles(master)
            | Self::GetSessionDefaults(master)
            | Self::ListModels(master, _)
            | Self::ListLocalModels(master, _)
            | Self::GetMasterInfo(master)
            | Self::ListDevices(master)
            | Self::ListInvites(master) => *master,
            Self::GetProjectEnvironment(project) | Self::InspectEnvironment(project) => {
                project.master()
            }
            Self::GetSession(session)
            | Self::ReadBlob { session, .. }
            | Self::ListScratch { session, .. }
            | Self::ReadScratch { session, .. }
            | Self::ReadSummaryChoice { session, .. }
            | Self::ReadChildren { session, .. }
            | Self::ReadScripts { session, .. }
            | Self::ReadToolArgs { session, .. }
            | Self::ListQueue { session, .. }
            | Self::GetWorkItem { session, .. } => session.master(),
        }
    }
}

/// Which deltas an opened session receives.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeltaPreference {
    /// Durable events only.
    Off,
    /// Live block and tool-output deltas too, when the master grants them.
    On,
    /// As [`DeltaPreference::On`], plus tool-argument deltas when the master
    /// grants `tool_args_deltas`; they arrive as [`SessionChange::ToolArgs`].
    ///
    /// [`SessionChange::ToolArgs`]: crate::view::SessionChange::ToolArgs
    OnWithToolArgs,
}

/// Whether an opened session stays live after replay.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FollowMode {
    /// Replay, then live.
    Live,
    /// Replay, then stop.
    ReplayOnly,
}

/// What a UI asks the client core to do.
#[derive(Eq, PartialEq)]
pub enum Intent {
    /// Connects a known master now.
    Connect(MasterId),
    /// Closes a master's connection and stops retrying.
    Disconnect(MasterId),
    /// Redeems an invite on a master that asked for pairing.
    Pair {
        /// The master.
        master: MasterId,
        /// The invite.
        ticket: PairingTicket,
    },
    /// A durable change under a fresh random idempotency key.
    Mutate(Mutation),
    /// Replaces the master's saved session defaults as a whole; answered with
    /// [`IntentReply::SessionDefaults`]. Absolute, so never queued or replayed.
    SetSessionDefaults {
        /// The master.
        master: MasterId,
        /// The new defaults.
        defaults: SessionDefaults,
    },
    /// Replaces the settings of a model server; answered with [`IntentReply::ModelServer`].
    /// Absolute, so never queued or replayed.
    SetModelServer {
        /// The master.
        master: MasterId,
        /// The server with its new settings.
        server: ModelServerView,
    },
    /// Changes a project's command environment; answered with
    /// [`IntentReply::ProjectEnvironment`]. Never queued or replayed: each change is an
    /// approval of the state the user saw.
    ChangeEnvironment {
        /// The project.
        project: Q<ProjectId>,
        /// The change.
        change: EnvironmentChange,
    },
    /// One-shot unsaved local endpoint probe; never queued or replayed.
    ProbeLocalModels {
        /// The master.
        master: MasterId,
        /// Endpoint base URL.
        base_url: String,
        /// Optional API key, kept only until this request is sent.
        secret: Option<SecretBytes>,
    },
    /// A durable change under a caller-chosen idempotency key, so a separate
    /// process can retry it safely: the master replays the original answer.
    ///
    /// The key must be a UUIDv4, else the intent fails with
    /// [`IntentFailure::InvalidRequest`] naming `idempotency_key`. Every resend
    /// carries it verbatim; a key the master already holds for a different
    /// change fails with [`IntentFailure::IdempotencyConflict`]. A rebased
    /// conflict is a different change and takes a fresh random key.
    MutateKeyed {
        /// The change.
        mutation: Mutation,
        /// The key every send carries.
        key: IdempotencyKey,
    },
    /// A one-shot read.
    Read(ReadRequest),
    /// Starts following a session; a dropped link resumes from the local cursor.
    OpenSession {
        /// The session.
        session: Q<SessionId>,
        /// Which deltas to receive.
        deltas: DeltaPreference,
        /// Whether to stay live.
        follow: FollowMode,
    },
    /// Stops following a session and forgets its model.
    CloseSession(Q<SessionId>),
    /// Follows the master's attention feed: replay from the local cursor, then
    /// live, resubscribed after every reconnect. Drives [`ClientEvent::Notify`].
    ///
    /// [`ClientEvent::Notify`]: crate::view::ClientEvent::Notify
    SubscribeAttention(MasterId),
    /// Stops following the attention feed; the projection is kept.
    UnsubscribeAttention(MasterId),
    /// Follows a session's queue: snapshot or resume from the local cursor,
    /// then live, resubscribed after every reconnect. Read it with
    /// [`ClientState::queue`].
    ///
    /// [`ClientState::queue`]: crate::ClientState::queue
    OpenQueue {
        /// The session.
        session: Q<SessionId>,
        /// Recent terminal items a snapshot includes, 0..64.
        include_terminal: u16,
    },
    /// Stops following a session's queue and forgets its projection.
    CloseQueue(Q<SessionId>),
    /// Removes one recoverable local copy of a submitted message.
    /// The outbox's delivery and retries are unaffected.
    DiscardFailedDraft {
        /// The session the message was sent to.
        session: Q<SessionId>,
        /// The original send.
        draft: IntentId,
    },
    /// Answers a change held in [`IntentStatus::Conflict`].
    ResolveConflict {
        /// The master.
        master: MasterId,
        /// The conflicted change's intent.
        intent: IntentId,
        /// Rebase or discard.
        resolution: ConflictResolution,
    },
}

impl fmt::Debug for Intent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProbeLocalModels { master, .. } => formatter
                .debug_struct("Intent::ProbeLocalModels")
                .field("master", master)
                .field("base_url", &"<redacted>")
                .field("secret", &"<redacted>")
                .finish(),
            Self::SetSessionDefaults { master, defaults } => formatter
                .debug_struct("SetSessionDefaults")
                .field("master", master)
                .field("defaults", defaults)
                .finish(),
            Self::SetModelServer { master, server } => formatter
                .debug_struct("SetModelServer")
                .field("master", master)
                .field("server", server)
                .finish(),
            Self::ChangeEnvironment { project, change } => formatter
                .debug_struct("ChangeEnvironment")
                .field("project", project)
                .field("change", change)
                .finish(),
            Self::Connect(master) => formatter.debug_tuple("Connect").field(master).finish(),
            Self::Disconnect(master) => formatter.debug_tuple("Disconnect").field(master).finish(),
            Self::Pair { master, ticket } => formatter
                .debug_struct("Pair")
                .field("master", master)
                .field("ticket", ticket)
                .finish(),
            Self::Mutate(mutation) => formatter.debug_tuple("Mutate").field(mutation).finish(),
            Self::MutateKeyed { mutation, key } => formatter
                .debug_struct("MutateKeyed")
                .field("mutation", mutation)
                .field("key", key)
                .finish(),
            Self::Read(read) => formatter.debug_tuple("Read").field(read).finish(),
            Self::OpenSession {
                session,
                deltas,
                follow,
            } => formatter
                .debug_struct("OpenSession")
                .field("session", session)
                .field("deltas", deltas)
                .field("follow", follow)
                .finish(),
            Self::CloseSession(session) => formatter
                .debug_tuple("CloseSession")
                .field(session)
                .finish(),
            Self::SubscribeAttention(master) => formatter
                .debug_tuple("SubscribeAttention")
                .field(master)
                .finish(),
            Self::UnsubscribeAttention(master) => formatter
                .debug_tuple("UnsubscribeAttention")
                .field(master)
                .finish(),
            Self::OpenQueue {
                session,
                include_terminal,
            } => formatter
                .debug_struct("OpenQueue")
                .field("session", session)
                .field("include_terminal", include_terminal)
                .finish(),
            Self::CloseQueue(session) => {
                formatter.debug_tuple("CloseQueue").field(session).finish()
            }
            Self::DiscardFailedDraft { session, draft } => formatter
                .debug_struct("DiscardFailedDraft")
                .field("session", session)
                .field("draft", draft)
                .finish(),
            Self::ResolveConflict {
                master,
                intent,
                resolution,
            } => formatter
                .debug_struct("ResolveConflict")
                .field("master", master)
                .field("intent", intent)
                .field("resolution", resolution)
                .finish(),
        }
    }
}

impl Intent {
    /// The master this intent concerns.
    pub fn master(&self) -> MasterId {
        match self {
            Self::Connect(master)
            | Self::Disconnect(master)
            | Self::SubscribeAttention(master)
            | Self::UnsubscribeAttention(master) => *master,
            Self::Pair { master, .. } | Self::ResolveConflict { master, .. } => *master,
            Self::ProbeLocalModels { master, .. }
            | Self::SetSessionDefaults { master, .. }
            | Self::SetModelServer { master, .. } => *master,
            Self::ChangeEnvironment { project, .. } => project.master(),
            Self::Mutate(mutation) | Self::MutateKeyed { mutation, .. } => mutation.master(),
            Self::Read(read) => read.master(),
            Self::OpenSession { session, .. }
            | Self::CloseSession(session)
            | Self::OpenQueue { session, .. }
            | Self::CloseQueue(session)
            | Self::DiscardFailedDraft { session, .. } => session.master(),
        }
    }
}
