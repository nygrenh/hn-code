//! View types: the only surface user interfaces build on.
//!
//! Nothing here names a protocol DTO. Registry codes retain unknown values.
//! Snapshots share turns by `Arc`; a change clones only the turn it touches.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only composes view types"
)]
use crate::prelude::*;

use id_base::MasterId;

pub use ahead::{AheadApproval, AheadView};
pub use attention::{
    AttentionEntry, AttentionState, AttentionView, Notification, NotifyKind, ResolvedApprovalView,
};
pub use blob::{AttemptView, BlobText, BlobTextStep, MAX_BLOB_TEXT_BYTES, WorkItemDetailView};
pub use catalog::{
    ApprovalRespondedView, ApprovalSummaryView, BlobChunkView, ContextWindow, MasterInfoView,
    ModelServerSettings, ModelServerView, ModelTarget, OpenRouterView, ProfileParams, ProfileView,
    ProjectView, ProviderView, ReasoningChoice, SessionDetailView, SessionListView,
    SessionPermissions, SessionRow, SessionRuleView, StopAcceptedView, StopTargetView, ToolView,
    ViewSource, WorkItemView,
};
pub use choice::{
    ChoiceEnd, ChoiceModelView, ChoiceQuestion, ChoiceRespondedView, ChoiceStanding, ChoiceView,
    ChoicesView, EndedChoice, ModelUnusable, SummaryChoiceView, SummaryCost, SummaryForecast,
    WriterOutlook,
};
pub use codes::{
    ApprovalOutcome, ApprovalState, AttemptState, BlockAbortReason, BlockKind, CapturePhase,
    CatalogFreshness, ChoiceEvidence, ChoiceWork, DataCollection, DeviceKind, Effects,
    EnvironmentProblem, EnvironmentStatus, FailureClass, FallbackPolicy, FileChange,
    InterruptReason, ItemKind, ItemState, LaneKind, LocalModelListStatus, Modality, Mode,
    ModelParam, NotFoundEntity, OutputStream, PageReset, ParameterPolicy, Permission, PlanOutcome,
    PlanStart, PolicyDecision, ProviderKind, Quantization, QueueOrder, ReasoningBudgetSupport,
    ReasoningLevel, ReasoningRequirement, ReasoningVisibility, Retention, RpcCode, ScratchKind,
    SessionStatus, SortBy, SortPartition, SummaryCause, SummaryMethod, SummaryWriter, TitleSource,
    TokenBasis, ToolEffect, ToolStatus, TurnOrigin, TurnOutcome, TurnPhase, UsageLevel,
    WindowSource, WithdrawnReason, WorkspaceOutcome,
};
pub use connection::{
    ConnectionView, DeviceView, MasterPhase, MasterSpec, PairingSecret, PairingTicket, VersionSkew,
};
pub use devices::{CreatedInvite, DeviceInfoView, InviteInfoView, InviteLink};
pub use environment::{
    ActiveEnvironmentView, CaptureStateView, CapturedEnvironmentView, EnvironmentChange,
    EnvironmentSourceView, EnvironmentStateView, EnvironmentSummaryView, ProjectEnvironmentView,
    SourceState, StaleSource,
};
pub use event::{
    AttentionChange, ClientEvent, IntegrityFailure, IntegrityFault, OutputSource,
    ProtocolViolation, SessionChange,
};
pub use intent::{
    AllowRule, ApprovalDecision, ApprovalFilter, ApprovalTimeoutChange, BaseUrlChange,
    ConflictPolicy, ConflictResolution, Delivery, DeltaPreference, FolderProblem, FollowMode,
    IncludeArchived, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, MAX_AUTO_REBASES,
    Mutation, MutationKind, OutboxPersistence, OutboxRow, OutboxState, PageCursor,
    PreconditionView, ProfileChange, QueueMove, ReadRequest, Replayed, RpcFailure,
    RpcFailureDetail, RuleMatcher, SecretBytes, SendPreview, SessionDefaults, SessionPolicyChoice,
    StopRequest, TurnOverrides, UploadProgress,
};
pub use invite::{InviteParts, MAX_INVITE_ENDPOINTS, MAX_INVITE_LABEL};
pub use local_server::{LOCAL_SERVER_CANDIDATES, LocalServerFinding, LocalServerScan};
pub use merged::{MasterListPart, MasterRow, MergedMasters};
pub use models::{
    CatalogRefresh, CivilDate, LocalModelView, LocalModelsView, MAX_MODEL_PAGE, ModelPageView,
    ModelPricingView, ModelView, ModelsQuery, NINFER_LOCAL_BASE_URL, ProbedLocalModelsView,
    ReasoningSupportView,
};
pub use money::{CostView, PriceView, format_usd};
pub use plan::{
    PlanAnswer, PlanDecision, PlanDecisionView, PlanRefusal, PlanRespondedView, PlanStanding,
    PlanView, PlansView, WaitingPlanView,
};
pub use queue::{ProvisionalItem, QueueEntry, QueueItemRow, QueueLane, QueueView};
pub use requests::{
    ActionOutcome, DraftFailure, FailedDraft, Fetch, IntentAction, MAX_PENDING, PendingState,
    PendingView, Remote, RemoteSource, RequestViews, Target,
};
pub use session::{
    Actor, AttachmentView, BlobRefView, BlockState, BlockView, BranchPosition, ContentView,
    KeptRecordView, MessageOrigin, OpenBlock, ProjectionState, RoundView, SessionView, StreamState,
    SyncState, TranscriptEntry, TurnFinish, TurnState, TurnView, UsageView, UserMessageView,
};
pub use summary::{
    ContextAnchor, ContextChoice, ContextPlace, ContextRootView, ContextSeed, KeptMessageView,
    RootStanding, SummariesView, SummaryMark, SummaryProblem, SummarySpent, SummaryState,
    SummaryView,
};
pub use tool::{
    ApprovalCardState, ApprovalResolution, ApprovalView, ChildSummaryView, DiffFileView,
    DiffSummaryView, LiveOutput, OutputTail, ToolCallState, ToolCallView, ToolResultView,
    WorkspaceActionResult, WorkspaceActionState, WorkspaceActionView, json_str_field,
    json_str_start,
};

pub use usage::{ContextUsage, SummaryHold, UsageFreshness, UsageParts, UsageWindow};
pub use work::{AttentionSummary, WorkStatus};

pub use protocol::{MAX_SCRATCH_ENTRIES, MAX_SCRIPT_PAGE_BYTES};
pub use scratch::{
    MAX_SCRATCH_RESTARTS, ScratchChunkView, ScratchContents, ScratchCursor, ScratchEntryView,
    ScratchFile, ScratchFileStep, ScratchName, ScratchPageView, ScratchProblem, ScratchStamp,
};
pub use script::{
    ChildCursor, ScriptCursor, ScriptPageView, ScriptRowView, ToolArgsOf, ToolArgsText,
    ToolArgsView, subject_text,
};

mod ahead;
mod attention;
mod blob;
mod catalog;
mod choice;
mod codes;
mod connection;
mod devices;
mod environment;
mod event;
mod intent;
mod invite;
mod local_server;
mod merged;
mod models;
mod money;
mod plan;
mod queue;
mod requests;
mod rule;
mod scratch;
mod script;
mod session;
mod summary;
mod tool;
mod usage;
mod work;

/// A master-qualified id: ids are unique per master only (D7.1).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Q<T> {
    master: MasterId,
    id: T,
}

impl<T> Q<T> {
    /// Qualifies `id` with its master.
    pub const fn new(master: MasterId, id: T) -> Self {
        Self { master, id }
    }

    /// The owning master.
    pub const fn master(&self) -> MasterId {
        self.master
    }

    /// The master-local id.
    pub const fn id(&self) -> &T {
        &self.id
    }
}
