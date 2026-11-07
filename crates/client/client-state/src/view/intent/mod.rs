//! What a UI asks for and how the answer comes back.
use crate::prelude::*;

use std::fmt;

use event_records::re_exports::BlobDigest;
use id_base::{IdempotencyKey, ItemId, MasterId, ProfileId, ProjectId, SessionId};
use protocol::WriteOnlySecret;

use super::catalog::{
    BlobChunkView, MasterInfoView, ProfileParams, ProfileView, ProjectView, SessionDetailView,
    SessionRow, StopAcceptedView, WorkItemView,
};
use super::codes::{ItemKind, Mode, NotFoundEntity, RpcCode, SessionStatus};
use super::connection::PairingTicket;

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
}

impl Mutation {
    /// The master this change goes to.
    pub fn master(&self) -> MasterId {
        match self {
            Self::RegisterProject { master, .. } | Self::AddProfile { master, .. } => *master,
            Self::CreateSession { project, .. } => project.master(),
            Self::RenameSession { session, .. }
            | Self::SendTurn { session, .. }
            | Self::Stop { session, .. } => session.master(),
        }
    }

    /// The session whose submission order this change keeps, if any.
    pub fn session(&self) -> Option<SessionId> {
        match self {
            Self::RenameSession { session, .. }
            | Self::SendTurn { session, .. }
            | Self::Stop { session, .. } => Some(*session.id()),
            Self::RegisterProject { .. } | Self::CreateSession { .. } | Self::AddProfile { .. } => {
                None
            }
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

/// Whether listings include archived rows.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IncludeArchived {
    /// Active rows only.
    No,
    /// Archived rows too.
    Yes,
}

/// An opaque continuation token of a paged listing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PageCursor(pub(crate) Vec<u8>);

/// A read. Not retried: while disconnected it fails with
/// [`IntentFailure::NotConnected`], and the caller decides.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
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
    /// Reads what the master offers.
    GetMasterInfo(MasterId),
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
}

impl ReadRequest {
    /// The master this read goes to.
    pub const fn master(&self) -> MasterId {
        match self {
            Self::ListProjects { master, .. } | Self::ListSessions { master, .. } => *master,
            Self::ListProfiles(master) | Self::GetMasterInfo(master) => *master,
            Self::GetSession(session) | Self::ReadBlob { session, .. } => session.master(),
        }
    }
}

/// Which deltas an opened session receives.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DeltaPreference {
    /// Durable events only.
    Off,
    /// Live block deltas too, when the master grants them.
    On,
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
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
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
    /// A durable change.
    Mutate(Mutation),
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
}

impl Intent {
    /// The master this intent concerns.
    pub fn master(&self) -> MasterId {
        match self {
            Self::Connect(master) | Self::Disconnect(master) => *master,
            Self::Pair { master, .. } => *master,
            Self::Mutate(mutation) => mutation.master(),
            Self::Read(read) => read.master(),
            Self::OpenSession { session, .. } | Self::CloseSession(session) => session.master(),
        }
    }
}

/// Whether a reply is an idempotent replay of an earlier success.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Replayed {
    /// First commit.
    No,
    /// The stored answer; nothing happened twice.
    Yes,
}

/// A successful answer.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum IntentReply {
    /// Done, nothing to report.
    Done,
    /// A project was created or changed.
    Project(ProjectView, Replayed),
    /// A session was created or changed.
    Session(SessionRow, Replayed),
    /// A profile was created or changed.
    Profile(ProfileView, Replayed),
    /// A work item was queued.
    Enqueued(Box<WorkItemView>, Replayed),
    /// A stop was accepted.
    StopAccepted(StopAcceptedView, Replayed),
    /// Project listing.
    Projects(Vec<ProjectView>),
    /// One page of sessions.
    Sessions {
        /// The rows.
        rows: Vec<SessionRow>,
        /// Continuation; `None` on the last page.
        next: Option<PageCursor>,
    },
    /// One session.
    SessionDetail(Box<SessionDetailView>),
    /// Profile listing.
    Profiles {
        /// The profiles.
        profiles: Vec<ProfileView>,
        /// Profile used for auto-titles.
        title_profile: Option<ProfileId>,
    },
    /// What the master offers.
    MasterInfo(Box<MasterInfoView>),
    /// One blob chunk.
    BlobChunk(BlobChunkView),
}

/// What the server state was when a precondition failed.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PreconditionView {
    /// Current revision.
    Revision(u32),
    /// The session is busy.
    SessionBusy(SessionStatus),
    /// The session is archived.
    Archived,
    /// The project is archived.
    ProjectArchived,
    /// The repository is already registered.
    AlreadyRegistered(ProjectId),
    /// The name is taken.
    NameTaken,
    /// Used by this many sessions.
    InUse(u32),
    /// A state this build shows only generically.
    Other,
}

/// Machine-readable detail of an RPC failure.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RpcFailureDetail {
    /// Nothing beyond the code.
    None,
    /// The field a bound check named.
    Field(String),
    /// What was missing.
    NotFound(NotFoundEntity),
    /// Why a precondition failed.
    Precondition(PreconditionView),
}

/// An RPC error as the UI sees it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RpcFailure {
    /// Code.
    pub code: RpcCode,
    /// Safe human message.
    pub message: String,
    /// Retry hint.
    pub retry_after_ms: Option<u32>,
    /// Detail.
    pub detail: RpcFailureDetail,
}

/// Why an intent ended without success.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum IntentFailure {
    /// No such master is registered.
    UnknownMaster,
    /// The master is not connected, and reads are not retried.
    NotConnected,
    /// Too many requests in flight; try again.
    Busy,
    /// The outbox is full; nothing was queued.
    OutboxFull,
    /// No secure randomness for an idempotency key; nothing was queued.
    EntropyUnavailable,
    /// The request breaks a bound; nothing was sent.
    InvalidRequest {
        /// The field.
        field: String,
    },
    /// The encoded request does not fit a frame.
    TooLarge,
    /// The read got no answer in time.
    Timeout,
    /// The connection dropped before a read was answered.
    ConnectionLost,
    /// The master replied with another kind than the request's own.
    UnexpectedResponse {
        /// The kind the request declares.
        expected: String,
        /// The kind that arrived.
        actual: String,
    },
    /// The reply did not decode.
    MalformedResponse,
    /// The master refused it for good.
    Rejected(RpcFailure),
    /// It lost a race; rebase on the current state or discard.
    Conflict(RpcFailure),
    /// Unconfirmed for too long; a resend needs the user's say-so.
    Abandoned,
    /// This master can no longer be used.
    MasterUnavailable,
}

impl fmt::Display for IntentFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownMaster => formatter.write_str("unknown master"),
            Self::NotConnected => formatter.write_str("master is not connected"),
            Self::Busy => formatter.write_str("too many requests in flight"),
            Self::OutboxFull => formatter.write_str("too many unconfirmed changes"),
            Self::EntropyUnavailable => formatter.write_str("no secure randomness available"),
            Self::InvalidRequest { field } => write!(formatter, "invalid {field}"),
            Self::TooLarge => formatter.write_str("request is too large"),
            Self::Timeout => formatter.write_str("request timed out"),
            Self::ConnectionLost => formatter.write_str("connection lost"),
            Self::UnexpectedResponse { expected, actual } => {
                write!(formatter, "expected {expected}, master sent {actual}")
            }
            Self::MalformedResponse => formatter.write_str("malformed reply"),
            Self::Rejected(failure) | Self::Conflict(failure) => {
                formatter.write_str(&failure.message)
            }
            Self::Abandoned => formatter.write_str("change was never confirmed"),
            Self::MasterUnavailable => formatter.write_str("master is unavailable"),
        }
    }
}

/// How far an intent has come.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum IntentStatus {
    /// In the outbox, not yet confirmed.
    Queued,
    /// Sent but unanswered; it will be resent with the same key.
    Uncertain,
    /// Finished.
    Completed(IntentReply),
    /// Finished without success.
    Failed(IntentFailure),
}

/// An outbox entry's state.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OutboxState {
    /// Not sent yet, or waiting to be retried after `busy`.
    Pending,
    /// Sent on the current connection.
    Sent,
    /// Sent, outcome unknown; to be resent with the same key.
    Uncertain,
}

/// One unconfirmed change; queue projections show these as provisional rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutboxRow {
    /// The intent.
    pub intent: IntentId,
    /// The key every send of this change carries.
    pub idempotency_key: IdempotencyKey,
    /// The session whose order it keeps.
    pub session: Option<SessionId>,
    /// The item kind it will create, for a turn.
    pub item_kind: Option<ItemKind>,
    /// State.
    pub state: OutboxState,
    /// Sends so far.
    pub attempts: u32,
}
