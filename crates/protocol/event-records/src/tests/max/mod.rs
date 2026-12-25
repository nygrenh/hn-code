//! Largest valid value of every body field type, for the size proof.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::{
    ApprovalId, AttemptId, BlockId, ContextRootId, ItemId, MasterId, MessageId, PlanId, ProfileId,
    ProjectId, RuleId, SummaryChoiceId, SummaryId, ToolCallId, TurnId,
};
use integrity_base::{BlobDigest, EnvironmentIdentity};
use money_base::PicoUsd;
use time_base::Timestamp;

use crate::{
    AllowRule, ApprovalOutcome, ApprovalScope, ArgsContent, AttachmentName, AttachmentRef,
    AutoHold, BlobRef, BlockAbortReason, BlockKind, BoundedText, BoundedVec, BranchCause,
    CaptureLoss, CaptureState, ChildDigest, ChildGroup, ChildGroupCounts, ChoiceEvidence,
    ChoiceModel, ChoiceOutcome, Content, ContextSeed, DiffFile, DiffSummary, Effect, EffectSet,
    Effects, FailureClass, FileChange, FileCounts, FinishReason, GitRev, InterruptReason,
    ItemState, KeptMessage, MAX_BLOB_BYTES, MAX_INLINE_RESULT_BYTES, Matcher, MediaType, Mode,
    ModelCallStatus, NotableChild, OutputLimit, PlanDecision, PlanStart, PolicyDecision,
    RecoveryReason, ReplayBody, ReplayContent, ReplyCut, ResultContent, ResultField, ResultFields,
    ResultScalar, ResultValue, RoundAdmission, RoundCutoff, SEEN_FILES_MEDIA_TYPE, SeenFilesUpdate,
    StopResult, StopScope, StopTarget, SummaryCause, SummaryFailure, SummaryMethod, SummarySeed,
    TitleSource, ToolCapture, ToolDeadline, ToolOrigin, ToolResult, ToolStatus, ToolSubject,
    TurnOrigin, TurnOutcome, Usage, WithdrawnReason, WorkspaceOutcome,
};

/// Produces the value with the longest valid encoding (ext stays empty: v10
/// writers never write ext entries).
pub(crate) trait MaxInstance {
    fn max_instance() -> Self;
}

macro_rules! max_value {
    ($($type:ty => $value:expr),+ $(,)?) => {
        $( impl MaxInstance for $type { fn max_instance() -> Self { $value } } )+
    };
}

macro_rules! max_id {
    ($($type:ident),+ $(,)?) => {
        $( impl MaxInstance for $type { fn max_instance() -> Self { $type::from_bytes([0xff; 16]) } } )+
    };
}

macro_rules! max_code {
    ($($type:ident),+ $(,)?) => {
        $(
            impl MaxInstance for $type {
                fn max_instance() -> Self {
                    $type::REGISTERED.last().copied().expect("registry is not empty")
                }
            }
        )+
    };
}

max_value!(
    bool => true,
    u16 => u16::MAX,
    u32 => u32::MAX,
    u64 => u64::MAX,
    i32 => i32::MIN,
    BlobDigest => BlobDigest::from_bytes([0xff; 32]),
    EnvironmentIdentity => EnvironmentIdentity::from_bytes([0xff; 32]),
    MasterId => MasterId::from_bytes([0xff; 32]),
    Timestamp => Timestamp::MAX,
    EffectSet => EffectSet::KNOWN,
    GitRev => GitRev::new("f".repeat(64)).expect("valid git rev"),
    Usage => Usage {
        input: u64::MAX,
        output: u64::MAX,
        reasoning: u64::MAX,
        cache_read: u64::MAX,
        cache_write: u64::MAX,
        cost: Some(PicoUsd::MAX),
        upstream_cost: Some(PicoUsd::MAX),
    },
    BlobRef => BlobRef {
        digest: BlobDigest::from_bytes([0xff; 32]),
        size: MAX_BLOB_BYTES,
        media_type: MediaType::new(format!("a/{}", "b".repeat(125))).expect("valid media type"),
    },
    ToolSubject => ToolSubject::Paths { paths: MaxInstance::max_instance(), omitted: u32::MAX },
    ToolDeadline => ToolDeadline::TurnBudget,
    ApprovalScope => ApprovalScope { effect: Effect::External, matcher: Matcher::ArgvPrefix, pattern: MaxInstance::max_instance() },
    ToolCapture => ToolCapture { state: CaptureState::Incomplete, retained_start: u64::MAX - 4096, retained_bytes: 4096, total_bytes: Some(u64::MAX), loss: Some(CaptureLoss::Interrupted), inline: Some(MaxInstance::max_instance()) },
    ToolResult => ToolResult { truncated: true, reason: Some(MaxInstance::max_instance()), fields: MaxInstance::max_instance() },
    ResultContent => ResultContent::Inline(MaxInstance::max_instance()),
    // One text that fills the inline bound with its name and the lengths and tags around it.
    ResultFields => ResultFields::new(vec![ResultField { name: MaxInstance::max_instance(), value: ResultValue::Scalar(ResultScalar::Text(BoundedText::new("x".repeat(MAX_INLINE_RESULT_BYTES - 70)).expect("text within its bound"))) }]).expect("valid fields"),
    SeenFilesUpdate => SeenFilesUpdate::Stored(BlobRef { media_type: MediaType::new(SEEN_FILES_MEDIA_TYPE).unwrap(), ..MaxInstance::max_instance() }),
    RoundAdmission => RoundAdmission { admitted: u32::MAX, cutoff: Some(RoundCutoff::Budget) },
    ReplyCut => ReplyCut::OutputLimit { output_tokens: u64::MAX, reasoning_tokens: u64::MAX, limit: OutputLimit::ContextWindow { tokens: u64::MAX } },
    ToolOrigin => ToolOrigin::Model { provider_call_id: MaxInstance::max_instance(), ordinal: u32::MAX },
    ChildDigest => ChildDigest { total: u32::MAX, started: u32::MAX, error: u32::MAX, peak_open: u32::MAX, undelivered: u32::MAX, unconsumed_reads: u32::MAX, unreleased_effects: u32::MAX, world_changing_started: true, partial_effects: Effects::Possible, groups: [ChildGroupCounts { admitted: u32::MAX, started: u32::MAX, statuses: [0,u32::MAX,0,0,0,0,0,0,0,0,0], nonzero_exit:u32::MAX }, ChildGroupCounts::default(), ChildGroupCounts::default(), ChildGroupCounts::default(), ChildGroupCounts::default(), ChildGroupCounts::default()], nonzero_exit: u32::MAX, notable: BoundedVec::new((0..4).map(|ordinal| NotableChild { id: MaxInstance::max_instance(), ordinal, group: ChildGroup::ReadFile, status: ToolStatus::Error, exit_code: Some(i32::MIN), partial_effects: Effects::Possible }).collect()).expect("bounded notable"), notable_omitted: u32::MAX-4, unreleased_first_names: MaxInstance::max_instance(), files: MaxInstance::max_instance(), ..ChildDigest::default() },
    FileCounts => FileCounts { files_read: u64::MAX, bytes_read: u64::MAX, listings: u64::MAX, scratch_writes: u64::MAX, scratch_bytes: u64::MAX },
    Content => Content::Inline(MaxInstance::max_instance()),
    ArgsContent => ArgsContent::Inline(MaxInstance::max_instance()),
    ReplayContent => ReplayContent {
        format: MaxInstance::max_instance(),
        body: MaxInstance::max_instance(),
    },
    ReplayBody => ReplayBody::Inline(MaxInstance::max_instance()),
    AttachmentRef => AttachmentRef {
        blob: MaxInstance::max_instance(),
        name: AttachmentName::new("n".repeat(255)).expect("valid name"),
    },
    AllowRule => AllowRule {
        rule_id: MaxInstance::max_instance(),
        tool_name: MaxInstance::max_instance(),
        effect: Effect::RunProcess,
        matcher: Matcher::PathGlob,
        pattern: MaxInstance::max_instance(),
        environment: MaxInstance::max_instance(),
    },
    DiffSummary => DiffSummary {
        blob: MaxInstance::max_instance(),
        files: MaxInstance::max_instance(),
        files_total: u32::MAX,
        insertions: u32::MAX,
        deletions: u32::MAX,
    },
    DiffFile => DiffFile {
        path: MaxInstance::max_instance(),
        change: MaxInstance::max_instance(),
        insertions: u32::MAX,
        deletions: u32::MAX,
    },
    ContextSeed => ContextSeed::Summary(Box::new(MaxInstance::max_instance())),
    SummaryFailure => SummaryFailure::Model(MaxInstance::max_instance()),
    SummarySeed => SummarySeed {
        summary_id: MaxInstance::max_instance(),
        content: MaxInstance::max_instance(),
        method: MaxInstance::max_instance(),
        requests: MaxInstance::max_instance(),
        usage: MaxInstance::max_instance(),
        served_model: MaxInstance::max_instance(),
        served_provider: MaxInstance::max_instance(),
        latency_ms: MaxInstance::max_instance(),
    },
    ChoiceModel => ChoiceModel {
        profile_id: MaxInstance::max_instance(),
        provider_kind: MaxInstance::max_instance(),
        model: MaxInstance::max_instance(),
    },
    ChoiceOutcome => ChoiceOutcome::Withdrawn(MaxInstance::max_instance()),
    KeptMessage => KeptMessage {
        message_id: MaxInstance::max_instance(),
        kept_bytes: MaxInstance::max_instance(),
    },
    StopTarget => StopTarget {
        item_id: MaxInstance::max_instance(),
        prior: MaxInstance::max_instance(),
        result: MaxInstance::max_instance(),
    },
);

max_id!(
    ApprovalId,
    AttemptId,
    BlockId,
    ContextRootId,
    ItemId,
    MessageId,
    PlanId,
    ProfileId,
    ProjectId,
    RuleId,
    SummaryChoiceId,
    SummaryId,
    ToolCallId,
    TurnId,
);

max_code!(
    ApprovalOutcome,
    AutoHold,
    BlockAbortReason,
    BlockKind,
    BranchCause,
    ChoiceEvidence,
    Effect,
    Effects,
    FailureClass,
    FileChange,
    FinishReason,
    InterruptReason,
    ItemState,
    Matcher,
    Mode,
    ModelCallStatus,
    PlanDecision,
    PlanStart,
    PolicyDecision,
    RecoveryReason,
    StopResult,
    StopScope,
    SummaryCause,
    SummaryMethod,
    TitleSource,
    ToolStatus,
    TurnOrigin,
    TurnOutcome,
    WithdrawnReason,
    WorkspaceOutcome,
);

impl<const MAX: usize> MaxInstance for BoundedText<MAX> {
    fn max_instance() -> Self {
        BoundedText::new("x".repeat(MAX)).expect("text at its bound")
    }
}

impl<T, const MAX: usize> MaxInstance for BoundedVec<T, MAX>
where
    T: MaxInstance,
{
    fn max_instance() -> Self {
        BoundedVec::new((0..MAX).map(|_| T::max_instance()).collect()).expect("list at its bound")
    }
}

impl<T> MaxInstance for Option<T>
where
    T: MaxInstance,
{
    fn max_instance() -> Self {
        Some(T::max_instance())
    }
}

#[test]
fn child_digest_fits_its_stored_bound() {
    let digest = ChildDigest::max_instance();
    let size = serde_base::encode(&digest).unwrap().len();
    // The largest digest leaves counts at zero that may use five bytes each.
    let all_counts_bound = size + 6 * 13 * 4;
    assert!(all_counts_bound <= 1536, "{all_counts_bound} bytes");
}

#[test]
fn the_largest_diff_summary_fits_its_stored_bound() {
    let size = serde_base::encode(&DiffSummary::max_instance())
        .unwrap()
        .len();
    assert!(size <= 16_384, "{size} bytes");
}

#[test]
fn the_largest_approval_with_the_largest_diff_fits_one_event() {
    let approval = crate::ApprovalRequested::max_instance();
    assert_eq!(approval.args_preview.len(), 2048);
    let diff = approval.proposed_diff.as_ref().expect("a proposed diff");
    assert_eq!(diff.files.len(), 32);
    let record = crate::EventRecord::new(
        crate::ChainLink::genesis(id_base::SessionId::from_bytes([7; 16])),
        crate::RecordMeta {
            event_id: id_base::EventId::from_bytes([9; 16]),
            occurred_at: time_base::Timestamp::UNIX_EPOCH,
            actor: crate::Actor::Master,
        },
        &crate::EventBody::from(approval),
    )
    .unwrap();
    crate::EncodedRecord::encode(record).unwrap();
}
