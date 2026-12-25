//! Shared wire types (S3-2 §3.0) and common bounds.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only re-exports"
)]
use crate::prelude::*;

pub use choice::{
    ApprovalFilter, Archived, Availability, Delivery, DeltaMode, End, Follow, HasSecret, IsSelf,
    Page, Present, Replayed,
};
pub use codes::{
    ApprovalOutcome, ApprovalState, AttemptState, BlockKind, CapturePhaseW, CatalogStale,
    ChoiceEvidenceCode, ChoiceWorkCode, DataCollectionCode, DeviceKind, Effects, EndReason,
    EnvironmentProblemW, EnvironmentStatusW, FailureClass, FallbackPolicyCode, FileChangeW,
    GoodbyeReason, ItemKind, ItemState, LaneKind, LocalModelListStatus, ModalityCode, Mode,
    ModelParamCode, ModelUnusableCode, OutputStream, PageReset, ParameterPolicyCode, Permission,
    PlanOutcome, PlanStart, PriceKind, ProviderKindCode, QuantizationCode, QueueOrderCode,
    ReasoningBudgetSupport, ReasoningLevel, ReasoningModeCode, ReasoningRequirement,
    ReasoningVisibilityCode, RefreshCatalog, ResetReason, RetentionCode, SessionStatus, SortByCode,
    SortPartitionCode, SummaryMethodCode, SummaryWriterCode, TitleSource, TokenBasisCode,
    ToolEffect, TurnPhase, UsageLevelCode, WindowSourceCode, WithdrawnReasonCode,
};
pub use content::{
    AllowRuleSpecW, AllowRuleW, AttachmentRefW, BlobRefW, ItemStateW, MAX_ATTACHMENTS,
    MAX_FILE_NAME, MAX_INLINE_TEXT, MAX_MATCHER_ARGS, MAX_MATCHER_TEXT, MAX_MEDIA_TYPE,
    MAX_OUTCOME_MESSAGE, MAX_PREVIEW, MessageContent, OutcomeW, RuleMatcher, SessionFlags,
    TurnOverrides,
};
pub use open::{Ext, MAX_EXT_BYTES, MAX_EXT_ENTRIES, OpenCode, OpenEnum};
pub use value::{
    MAX_PAGE_TOKEN, PageToken, StaticPub, UnixMillis, WireActor, WireBytes, WireDigest,
    WireEventHash,
};

pub(crate) use open::ext_list;
pub(crate) use value::name;

/// Most bytes of a name (device, profile, master, tool).
pub const MAX_NAME: usize = 64;
/// Most bytes of a session title.
pub const MAX_TITLE: usize = 200;
/// Most bytes of a path.
pub const MAX_PATH: usize = 4_096;
/// Largest blob chunk under postcard (`max_blob_chunk`).
pub const MAX_BLOB_CHUNK_POSTCARD: usize = 49_152;
/// Largest blob chunk under JSON (`max_blob_chunk`).
pub const MAX_BLOB_CHUNK_JSON: usize = 32_768;
/// Largest upload (`max_upload`).
pub const MAX_UPLOAD: u64 = 64 * 1024 * 1024;
/// Most entries in one push list; the sender also packs to `max_body`.
pub const MAX_PUSH_ENTRIES: usize = 1_024;

mod choice;
mod codes;
mod content;
mod open;
mod value;
