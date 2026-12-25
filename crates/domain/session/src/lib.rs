//! The pure session aggregate (S3-1 §2.3-§2.10, S3-3 §3-§5).
//!
//! No I/O, no async runtime, no SQL, no protocol DTOs. The actor plans a change
//! against a [`Session`], commits the resulting [`SessionCommit`] through the
//! [`SessionDb`] port, and only then adopts the planned next state.
//!
//! - [`SessionEvent`] holds typed domain events with explicit `TryFrom` conversions
//!   to and from `hn-code-event-records` bodies. Passive shared body values (see
//!   [`re_exports`]) are reused rather than mirrored. Mode, effect, failure class,
//!   effects and interrupt reason are the closed work-queue types, so an unknown code
//!   there fails conversion; the other codes stay open.
//! - [`project`] validates one record against the S3-3 §4.4 table and returns the
//!   [`ProjectionDelta`] of §5.1. [`rebuild`] folds a whole chain.
//! - [`Policy`] evaluates mode and allow-rules, [`derive_status`] the status,
//!   [`TurnTree`] the branch rules, and [`ApprovalEntry`] first-writer-wins.
//! - [`CommitBuilder`] composes one transaction and enforces completion atomicity:
//!   a turn or workspace end and its item's terminal state are in one commit.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    session_err {
        InvalidValue { field: &'static str },
        InvalidEvent { field: &'static str },
        Validation { rule: ValidationRule },
        UnknownCriticalKind { kind: u16 },
        Queue { kind: work_queue::ErrorKind },
        Record { kind: event_records::ErrorKind },
        Entropy,
        Conflict { entity: SessionEntity, field: &'static str, current: ConflictCurrent },
        IdempotencyConflict,
        NotFound { entity: SessionEntity },
        FenceLost,
        Corrupt { entity: SessionEntity, detail: &'static str },
        LimitExceeded { limit: SessionLimit },
        SchemaMismatch,
        Misconfigured,
        Busy,
        Database,
        Io
    }
);

pub use approval::{ApprovalDecision, ApprovalEntry, ApprovalState, DenyReason};
pub use commit::{
    AttemptChange, BlobHold, BlobHolder, BlobRegistration, CommitBuilder, CommitReceipt, NewEvent,
    PlannedCommit, QueueWrite, SessionCommit, StopTargetRecord,
};
pub use content::{
    ContentPlacement, MAX_ARGS_INLINE_BYTES, MAX_CONTENT_PREVIEW_BYTES, MAX_INLINE_TEXT_BYTES,
    MAX_OUTPUT_PREVIEW_BYTES, ResolvedMessage, content_preview, place_args, place_text,
};
pub use context_root::{
    Anchor, AutoHold, ContextRoot, ContextRootRecord, ContextStart, KeptMessage, MAX_KEPT_MESSAGES,
    MessagePlace, RootHead, RootPlace, RootSeed, SummaryMethod,
};
pub use context_view::{
    BranchTurn, ContextReader, ContextView, FailedAttempt, KeptText, PlanText, ReadFrom, ReadStep,
    RootText, RootView, RoundRecord, RoundUsage, ThinkingRead,
};
pub use event::{
    ActiveBranchSet, AllowRuleAdded, ApprovalRequested, ApprovalResolution, ApprovalResolved,
    BlockAborted, BlockCompleted, BlockStarted, ContextRootCreated, ContextRootSelected,
    ContextSummaryFailed, ContextSummaryStarted, ModelCallCompleted, ModelCallStarted, PlanDecided,
    PlanProposed, PolicySet, Recovered, RoundAdmissionClosed, SessionCreated, SessionEvent,
    SteerDelivered, StopApplied, StopRequested, SummaryChoiceAsked, SummaryChoiceResolved,
    SummaryRun, TitleSet, TitleSource, ToolCallCompleted, ToolCallRequested, ToolCallStarted,
    TurnEnd, TurnFinished, TurnLineage, TurnStarted, UserMessage, WorkspaceActionEnd,
    WorkspaceActionFinished, WorkspaceActionStarted,
};
pub use failure::{ConflictCurrent, SessionEntity, SessionLimit, ValidationRule};
pub use idempotency::{
    ActorKey, CommandKindText, IDEMPOTENCY_RETENTION, IdempotencyOutcome, IdempotencyRecord,
    IdempotencyRef, IdempotencyStatus, QUEUE_CHANGE_RETENTION, approval_digest, check_idempotency,
    choice_digest, plan_digest,
};
pub use ids::IdSource;
pub use plan::{
    ChoiceNeed, Completion, CompletionPath, FailedSummary, MessageSource, ModelChoice,
    OpenBlockEnd, RecoveryInput, Session, SessionKey, SessionSeed, SpoolOwner, SpooledOutput,
    StopOrigin, SummaryClaim, TurnClaim, TurnPlacement, TurnSummary, WorkspaceEnd, WrittenSummary,
};
pub use policy::{AllowRule, MAX_LIVE_RULES, Policy, ToolArgs, ToolDecision};
pub use project::{ProjectionChange, ProjectionDelta, TurnEnded, project, rebuild};
pub use proposal::{
    MAX_PLAN_BYTES, MAX_PLAN_TITLE_BYTES, PlanAnswer, PlanChoice, PlanConflict, PlanDecision,
    PlanDecisionRecord, PlanDraft, PlanHead, PlanRecord, PlanStanding,
};
pub use record::{
    AllowRuleRecord, ApprovalRecord, BlockRecord, BlockState, MessageOrigin, MessageRecord,
    ModelCallRecord, SeenFilesRecord, ToolCallRecord, ToolCallState, TurnRecord, TurnState,
    WorkspaceActionRecord,
};
pub use state::{RunningTurn, SessionState, ToolPhase, ToolRun};
pub use status::{ErrorReason, SessionStatus, StatusInputs, derive_status, error_mark_from_rows};
pub use store::{
    ActiveParentProgress, ActorInstance, ApprovalListFilter, CallFilter, CallHead, ChildCursor,
    ChildPage, EventPage, Fence, Lease, OpenChildren, OpenMode, ParentTurn, QueueChange,
    QueueDelta, QueueMeta, QueueRead, QueueSnapshot, RunningRows, RunningToolProgress,
    ScriptCursor, ScriptPage, SessionDb, SessionMeta, SessionSnapshot, SessionStore,
    SessionSummary, TitleOrigin, subject_text,
};
pub use summary::{OpenSummary, SummaryCause, SummaryEnd, SummaryFailure, SummaryRecord};
pub use summary_choice::{
    ChoiceEnd, ChoiceEvidence, ChoiceQuestion, ChoiceResolution, ChoiceSize, SummaryChoiceRecord,
    SummaryChoices, SummaryWriter, WithdrawnReason,
};
pub use tree::{TurnOrigin, TurnTree};

// Declared first so its macros are in textual scope for every module.
#[macro_use]
mod macros;

mod approval;
mod commit;
mod content;
mod context_root;
mod context_view;
mod convert;
mod event;
mod failure;
mod idempotency;
mod ids;
mod plan;
mod policy;
mod project;
mod proposal;
mod record;
mod state;
mod status;
mod store;
mod summary;
mod summary_choice;
mod tree;

pub mod prelude;
pub mod re_exports;
