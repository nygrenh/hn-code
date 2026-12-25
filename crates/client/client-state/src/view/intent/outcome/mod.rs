//! How an intent ends: replies, failures and outbox rows.
use crate::prelude::*;

use std::fmt;

use id_base::{IdempotencyKey, InviteId, ItemId, ProfileId, ProjectId, SessionId};

use super::super::blob::WorkItemDetailView;
use super::super::catalog::{
    ApprovalRespondedView, ApprovalSummaryView, BlobChunkView, MasterInfoView, ModelServerView,
    ProfileView, ProjectView, SessionDetailView, SessionRow, StopAcceptedView, WorkItemView,
};
use super::super::choice::{ChoiceEnd, ChoiceRespondedView, SummaryChoiceView};
use super::super::codes::{
    ApprovalState, EnvironmentProblem, ItemKind, ItemState, NotFoundEntity, RpcCode, SessionStatus,
};
use super::super::devices::{CreatedInvite, DeviceInfoView, InviteInfoView};
use super::super::environment::{EnvironmentSourceView, ProjectEnvironmentView};
use super::super::models::{LocalModelsView, ModelPageView, ProbedLocalModelsView};
use super::super::plan::{PlanRefusal, PlanRespondedView};
use super::super::scratch::{ScratchChunkView, ScratchPageView, ScratchProblem};
use super::super::session::Actor;
use super::mutation::{MutationKind, SessionDefaults};
use super::{IntentId, PageCursor};
use crate::view::Target;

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
        /// The servers of the profiles.
        servers: Vec<ModelServerView>,
    },
    /// A model server after its settings changed.
    ModelServer(ModelServerView),
    /// The master's saved session defaults.
    SessionDefaults(SessionDefaults),
    /// A project's command environment after a read or a change.
    ProjectEnvironment(Box<ProjectEnvironmentView>),
    /// What a capture would read.
    EnvironmentSource(Box<EnvironmentSourceView>),
    /// What the master offers.
    MasterInfo(Box<MasterInfoView>),
    /// One page of a model catalogue.
    Models(Box<ModelPageView>),
    /// Models reported through a saved provider profile.
    LocalModels(Box<LocalModelsView>),
    /// Result of a one-shot unsaved endpoint probe.
    ProbedLocalModels(Box<ProbedLocalModelsView>),
    /// One blob chunk.
    BlobChunk(BlobChunkView),
    /// One page of a scratch folder.
    ScratchPage(ScratchPageView),
    /// One part of a scratch file.
    ScratchChunk(ScratchChunkView),
    /// Bounded historical child page.
    Children(crate::view::ScriptPageView<crate::view::ChildCursor>),
    /// Bounded historical script page.
    Scripts(crate::view::ScriptPageView<crate::view::ScriptCursor>),
    /// Exact argument byte range.
    ToolArgs(crate::view::ToolArgsView),
    /// This client's answer resolved the approval.
    ApprovalResponded(ApprovalRespondedView, Replayed),
    /// This client's answer decided the plan.
    PlanResponded(PlanRespondedView, Replayed),
    /// This client's answer chose who writes the summary.
    ChoiceResponded(ChoiceRespondedView, Replayed),
    /// The question which model writes a summary, and what each answer means now.
    SummaryChoice(Box<SummaryChoiceView>),
    /// A queued item was edited.
    QueueItemEdited(Box<WorkItemView>, Replayed),
    /// A session was deleted.
    SessionDeleted(Q<SessionId>, Replayed),
    /// A one-shot queue read.
    Queue {
        /// Items, non-terminal first.
        items: Vec<WorkItemView>,
        /// Queue feed position of this read.
        change_seq: u64,
        /// Whether every item fit; otherwise follow the queue instead.
        complete: bool,
    },
    /// Approval listing.
    Approvals {
        /// Newest request first.
        approvals: Vec<ApprovalSummaryView>,
        /// `before` of the next page of one session's listing; `None` at its end.
        next: Option<u64>,
    },
    /// Device listing, revoked devices included.
    Devices(Vec<DeviceInfoView>),
    /// A device was renamed or revoked.
    Device(Box<DeviceInfoView>, Replayed),
    /// Invite listing, without codes.
    Invites(Vec<InviteInfoView>),
    /// A new invite with its code; show it once, never store it.
    InviteCreated(Box<CreatedInvite>),
    /// An invite was revoked.
    InviteRevoked(InviteId, Replayed),
    /// One work item in full.
    WorkItem(Box<WorkItemDetailView>),
}

/// What the server state was when a precondition failed.
#[derive(Clone, Debug, Eq, PartialEq)]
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
    /// The approval was already resolved.
    ApprovalResolved {
        /// Its state.
        state: ApprovalState,
        /// Who resolved it.
        by: Option<Actor>,
    },
    /// The plan cannot be answered now, and why.
    PlanRefused(PlanRefusal),
    /// The question which model writes a summary ended first.
    ChoiceClosed(ChoiceEnd),
    /// The item's current state.
    ItemState(ItemState),
    /// Bytes of a staged upload the master has received.
    UploadOffset(u64),
    /// The upload has not received every byte.
    UploadIncomplete,
    /// A move target is in another lane.
    LaneMismatch,
    /// Sessions of the project are not archived.
    ActiveSessions(u32),
    /// The device is the master's last active one and cannot be revoked remotely.
    LastDevice,
    /// The invite was used, expired or revoked; a replay cannot return its code.
    InviteConsumed,
    /// A capture of the project's environment runs already.
    CaptureRunning,
    /// The project's environment cannot be used, and why.
    Environment(EnvironmentProblem),
    /// A state this build shows only generically.
    Other,
}

/// Why the master refused a folder as a project.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FolderProblem {
    /// The path does not exist.
    Missing,
    /// The path is a file or other non-folder.
    NotFolder,
    /// No git repository there, and none above it.
    NotRepository,
    /// Inside a repository, but not at its top.
    InsideRepository,
    /// Inside hn-code's own data folder.
    InsideDataDir,
    /// The master may not read it.
    Denied,
}

impl FolderProblem {
    /// Maps a wire reason on `repo_path`; `None` for any other reason.
    pub fn from_reason(reason: protocol::InvalidRequestReason) -> Option<Self> {
        Some(match reason {
            protocol::InvalidRequestReason::PATH_MISSING => Self::Missing,
            protocol::InvalidRequestReason::PATH_NOT_FOLDER => Self::NotFolder,
            protocol::InvalidRequestReason::PATH_NOT_REPOSITORY => Self::NotRepository,
            protocol::InvalidRequestReason::PATH_INSIDE_REPOSITORY => Self::InsideRepository,
            protocol::InvalidRequestReason::PATH_RESERVED => Self::InsideDataDir,
            protocol::InvalidRequestReason::PATH_DENIED => Self::Denied,
            _ => return None,
        })
    }
}

/// Machine-readable detail of an RPC failure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RpcFailureDetail {
    /// Nothing beyond the code.
    None,
    /// The field a bound check named.
    Field(String),
    /// Why a folder cannot be a project.
    Folder(FolderProblem),
    /// Why a scratch path cannot be read.
    Scratch(ScratchProblem),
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
    /// The idempotency key was already used for a different change; nothing
    /// changed. Retry the original change, or use a new key.
    IdempotencyConflict(RpcFailure),
    /// Unconfirmed for too long; a resend needs the user's say-so.
    Abandoned,
    /// The embedder discarded a conflicted change.
    Discarded,
    /// A long message could not be uploaded: the master stored other bytes,
    /// or kept losing the staged upload.
    UploadFailed,
    /// This master can no longer be used.
    MasterUnavailable,
    /// Another client, a stop, a timeout or a restart resolved the approval first.
    ApprovalResolved {
        /// How it was resolved.
        state: ApprovalState,
        /// Who resolved it.
        by: Option<Actor>,
    },
    /// The plan was decided or replaced, or the session moved on, first.
    PlanRefused(PlanRefusal),
    /// Another client answered the question first, or it no longer matters.
    ChoiceClosed(ChoiceEnd),
}

impl IntentFailure {
    /// A stable diagnostic name for machine output.
    pub const fn wire_name(&self) -> &'static str {
        match self {
            Self::UnknownMaster => "unknown_master",
            Self::NotConnected => "not_connected",
            Self::Busy => "busy",
            Self::OutboxFull => "outbox_full",
            Self::EntropyUnavailable => "entropy_unavailable",
            Self::InvalidRequest { .. } => "invalid_request",
            Self::TooLarge => "too_large",
            Self::Timeout => "timeout",
            Self::ConnectionLost => "connection_lost",
            Self::UnexpectedResponse { .. } => "unexpected_response",
            Self::MalformedResponse => "malformed_response",
            Self::Rejected(_) => "rejected",
            Self::Conflict(_) => "conflict",
            Self::IdempotencyConflict(_) => "idempotency_conflict",
            Self::Abandoned => "abandoned",
            Self::Discarded => "discarded",
            Self::UploadFailed => "upload_failed",
            Self::MasterUnavailable => "master_unavailable",
            Self::ApprovalResolved { .. } => "approval_resolved",
            Self::PlanRefused(_) => "plan_refused",
            Self::ChoiceClosed(_) => "choice_closed",
        }
    }
}

/// How far an intent has come.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IntentStatus {
    /// In the outbox, not yet confirmed.
    Queued,
    /// Sent but unanswered; it will be resent with the same key.
    Uncertain,
    /// Finished.
    Completed(IntentReply),
    /// A revision precondition lost a race and nothing was recorded. The change
    /// waits for [`Intent::ResolveConflict`]: rebase or discard.
    ///
    /// [`Intent::ResolveConflict`]: super::Intent::ResolveConflict
    Conflict(RpcFailure),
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
    /// Refused for a stale revision; waits for rebase or discard.
    Conflict,
}

/// How far a long message's upload has come.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct UploadProgress {
    /// Bytes the master acknowledged.
    pub received: u64,
    /// Total bytes.
    pub total: u64,
}

/// Whether an outbox entry survives this process exiting before it is confirmed.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OutboxPersistence {
    /// Eligible for the device store. A runtime write failure can prevent later recovery.
    Stored,
    /// Held in memory only: the outbox is not durable, or the change (a message
    /// that needs an upload, over [`crate::MAX_OUTBOX_PAYLOAD_BYTES`]) has no
    /// stored form. Lost if this process exits first.
    MemoryOnly,
}

/// Whether a provisional send can safely repeat its text inline.
#[derive(Clone, Eq, Hash, PartialEq)]
pub enum SendPreview {
    /// A bounded UTF-8 preview of a send submitted in this runtime that
    /// definitely has not been attempted.
    Unsent(String),
    /// It may already appear in the verified history. Show delivery status only.
    StatusOnly,
}

impl fmt::Debug for SendPreview {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsent(text) => formatter
                .debug_struct("Unsent")
                .field("text_bytes", &text.len())
                .finish(),
            Self::StatusOnly => formatter.write_str("StatusOnly"),
        }
    }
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
    /// Which change it is.
    pub kind: MutationKind,
    /// The action's precise target, including an item-specific stop.
    pub target: Target,
    /// Preview policy for a local message send.
    pub send_preview: Option<SendPreview>,
    /// The existing item it edits or retries.
    pub item: Option<ItemId>,
    /// Upload progress of a long message.
    pub upload: Option<UploadProgress>,
    /// Why it is held, in [`OutboxState::Conflict`].
    pub conflict: Option<RpcFailure>,
    /// Whether a stored representation can be produced for the device outbox.
    /// This records eligibility only; it does not assert that a write succeeded.
    pub persistence: OutboxPersistence,
}
