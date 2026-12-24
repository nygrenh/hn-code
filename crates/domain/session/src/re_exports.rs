//! Explicit boundary exports: the upstream types in this crate's public signatures.
//!
//! Shared stored-event values stay owned by `hn-code-event-records`, ids and time by
//! their base crates, and queue types by `hn-code-work-queue`.

pub use event_log::ChainHead;
pub use event_records::{
    ApprovalOutcome, ApprovalScope, ArgsContent, AttachmentName, AttachmentRef, BlobRef,
    BlockAbortReason, BlockKind, BoundedText, BoundedVec, BranchCause, CaptureLoss, CaptureState,
    ChildDigest, ChildGroup, ChildGroupCounts, Content, DiffFile, DiffSummary, EffectSet,
    Effects as RecordEffects, EncodedRecord, EventHash, EventKind, EventRecord, EventSeq,
    FileCounts, FinishReason, MediaType, ModelCallStatus, NotableChild, OutputLimit,
    REPLAY_MEDIA_TYPE, RESULT_MEDIA_TYPE, RecoveryReason, ReplayBody, ReplayContent, ReplyCut,
    ResultContent, ResultField, ResultFields, ResultRecords, ResultScalar, ResultValue,
    RoundAdmission, RoundCutoff, SeenFilesUpdate, StopResult, StopScope as StoredStopScope,
    StopTarget, ToolCapture, ToolDeadline, ToolOrigin, ToolResult, ToolStatus, ToolSubject, Usage,
    re_exports::PicoUsd,
};
pub use id_base::{
    ApprovalId, AttemptId, BlockId, ContextRootId, DeviceId, EventId, IdempotencyKey, ItemId,
    MasterId, MessageId, PlanId, ProfileId, ProjectId, RuleId, SessionId, SummaryChoiceId,
    SummaryId, ToolCallId, TurnId,
};
pub use integrity_base::{BlobDigest, EnvironmentIdentity};
pub use time_base::Timestamp;
pub use work_queue::{
    Actor, AllowMatcher, AllowRuleSpec, AllowRuleTool, ApprovalTimeout, Attribution, CommandDigest,
    CommandKind, Effect, Effects, ExecutionAttempt, FailureClass, FailureMessage, InterruptReason,
    ItemRevision, ItemState, Mode, PlanNote, PlanStart, QueueConfig, QueueLimits, QueueMutation,
    RulePattern, SetPolicy, StopScope, SummaryFocus, Title, UploadMediaType, WorkItem, WorkQueue,
};
