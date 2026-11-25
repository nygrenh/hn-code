//! Largest valid value of every body field type, for the size proof.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::{
    ApprovalId, AttemptId, BlockId, ItemId, MasterId, MessageId, ProfileId, ProjectId, RuleId,
    ToolCallId, TurnId,
};
use integrity_base::BlobDigest;
use money_base::PicoUsd;
use time_base::Timestamp;

use crate::{
    AllowRule, ApprovalOutcome, ArgsContent, AttachmentName, AttachmentRef, BlobRef,
    BlockAbortReason, BlockKind, BoundedText, BoundedVec, BranchCause, Content, DiffFile,
    DiffSummary, Effect, EffectSet, Effects, FailureClass, FileChange, FinishReason, GitRev,
    InterruptReason, ItemState, MAX_BLOB_BYTES, Matcher, MediaType, Mode, ModelCallStatus,
    PolicyDecision, RecoveryReason, ReplayBody, ReplayContent, StopResult, StopScope, StopTarget,
    TitleSource, ToolStatus, TurnOrigin, TurnOutcome, Usage, WorkspaceAction, WorkspaceOutcome,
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
    u32 => u32::MAX,
    u64 => u64::MAX,
    i32 => i32::MIN,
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
        effect: MaxInstance::max_instance(),
        matcher: Matcher::PathGlob,
        pattern: MaxInstance::max_instance(),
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
    StopTarget => StopTarget {
        item_id: MaxInstance::max_instance(),
        prior: MaxInstance::max_instance(),
        result: MaxInstance::max_instance(),
    },
);

max_id!(
    ApprovalId, AttemptId, BlockId, ItemId, MessageId, ProfileId, ProjectId, RuleId, ToolCallId,
    TurnId,
);

max_code!(
    ApprovalOutcome,
    BlockAbortReason,
    BlockKind,
    BranchCause,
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
    PolicyDecision,
    RecoveryReason,
    StopResult,
    StopScope,
    TitleSource,
    ToolStatus,
    TurnOrigin,
    TurnOutcome,
    WorkspaceAction,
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
