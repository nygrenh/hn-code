//! hn-code's canonical durable event format (S3-3 §4).
//!
//! A stored event is the postcard encoding of an [`EventRecord`]: a fixed
//! header (format, session, sequence, previous hash, event id, time, actor,
//! kind, flags) followed by the canonical body bytes of one registered kind.
//! The encoded bytes are stored, hashed and shipped unchanged (D9.4); their
//! hash is [`EventHash::of_record`]. [`EncodedRecord`] pairs those exact bytes
//! with the decoded header and the hash.
//!
//! Bodies are passive structs, frozen from 1.0, one per [`EventKind`] (rule E1), whose
//! bounds are enforced on encode and decode. Status-like fields are open codes
//! that preserve unknown values; every body ends with an [`ExtList`]. A record
//! of an unregistered kind decodes to [`EventBody::Unknown`] with its bytes
//! intact, so it still verifies.
//!
//! ```
//! use hn_code_event_records::{
//!     Actor, ChainLink, EncodedRecord, EventBody, EventRecord, ExtList, Mode, RecordMeta,
//!     SessionCreated,
//!     re_exports::{EventId, MasterId, ProjectId, SessionId, Timestamp},
//! };
//!
//! # fn main() -> Result<(), hn_code_event_records::Error> {
//! let body = SessionCreated {
//!     master_id: MasterId::from_bytes([1; 32]),
//!     project_id: ProjectId::from_bytes([2; 16]),
//!     mode: Mode::Agent,
//!     default_profile_id: None,
//!     ext: ExtList::empty(),
//! };
//! let meta = RecordMeta {
//!     event_id: EventId::from_bytes([3; 16]),
//!     occurred_at: Timestamp::UNIX_EPOCH,
//!     actor: Actor::Master,
//! };
//! let link = ChainLink::genesis(SessionId::from_bytes([4; 16]));
//! let record = EventRecord::new(link, meta, &body.into())?;
//! let encoded = EncodedRecord::encode(record)?;
//! let decoded = EncodedRecord::decode_strict(encoded.as_bytes().to_vec())?;
//! assert_eq!(decoded.hash(), encoded.hash());
//! assert!(matches!(decoded.record().decode_body()?, EventBody::SessionCreated(_)));
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    records_err {
        TooLarge { size: usize, max: usize },
        TooLong { max: usize, actual: usize },
        Encode,
        Decode,
        TrailingBytes,
        NonCanonical,
        UnsupportedFormat { format: u8 },
        InvalidHeader { field: &'static str },
        InvalidField { field: &'static str },
        CriticalFlagMismatch { kind: u16 },
        UnregisteredKind { kind: u16 },
        UnregisteredCode { code: &'static str, value: u16 },
        UnregisteredExt,
        SequenceOverflow
    }
);

pub use actor::Actor;
pub use body::{
    ActiveBranchSet, AllowRuleAdded, ApprovalRequested, ApprovalResolved, BlockAborted,
    BlockCompleted, BlockStarted, ContextRootCreated, ContextRootSelected, ContextSummaryFailed,
    ContextSummaryStarted, EventBody, KindBody, ModelCallCompleted, ModelCallStarted, PlanDecided,
    PlanProposed, PolicySet, Recovered, RoundAdmissionClosed, SessionCreated, SteerDelivered,
    StopApplied, StopRequested, SummaryChoiceAsked, SummaryChoiceResolved, TitleSet,
    ToolCallCompleted, ToolCallRequested, ToolCallStarted, TurnFinished, TurnStarted, UnknownBody,
    UserMessage, WorkspaceActionFinished, WorkspaceActionStarted,
};
pub use code::{
    ApprovalOutcome, AutoHold, BlockAbortReason, BlockKind, BranchCause, ChoiceEvidence, Effect,
    EffectSet, Effects, FailureClass, FileChange, FinishReason, InterruptReason, ItemState,
    Matcher, Mode, ModelCallStatus, PlanDecision, PlanStart, PolicyDecision, RecoveryReason,
    StopResult, StopScope, SummaryCause, SummaryMethod, TitleSource, ToolStatus, TurnOrigin,
    TurnOutcome, WithdrawnReason, WorkspaceOutcome,
};
pub use encoded::EncodedRecord;
pub use ext::{Ext, ExtList, MAX_EXT_ENTRIES, MAX_EXT_VALUE_BYTES};
pub use flags::EventFlags;
pub use integrity_base::EventHash;
pub use kind::{Criticality, EventKind, KindClass, KindInfo};
pub use record::{ChainLink, EventRecord, RecordMeta};
pub use seq::EventSeq;
pub use shared::{
    AllowRule, ApprovalScope, ArgsContent, AttachmentName, AttachmentRef, BlobRef, CaptureLoss,
    CaptureState, ChildDigest, ChildGroup, ChildGroupCounts, ChoiceModel, ChoiceOutcome, Content,
    ContextSeed, DiffFile, DiffSummary, FileCounts, GitRev, KeptMessage, MAX_BLOB_BYTES,
    MAX_INLINE_RESULT_BYTES, MAX_RESULT_BYTES, MediaType, NotableChild, OutputLimit,
    REPLAY_MEDIA_TYPE, RESULT_MEDIA_TYPE, ReplayBody, ReplayContent, ReplyCut, ResultContent,
    ResultField, ResultFields, ResultRecords, ResultScalar, ResultValue, RoundAdmission,
    RoundCutoff, SEEN_FILES_MEDIA_TYPE, SeenFile, SeenFiles, SeenFilesUpdate, SeenVersion,
    StopTarget, SummaryFailure, SummarySeed, ToolCapture, ToolDeadline, ToolOrigin, ToolResult,
    ToolSubject, Usage,
};
pub use text::{BoundedBytes, BoundedText};
pub use vec::BoundedVec;

/// The only event record format this crate reads and writes.
pub const EVENT_FORMAT: u8 = 1;

/// Maximum encoded size of one event record in bytes.
pub const MAX_EVENT_BYTES: usize = 32 * 1024;

mod actor;
mod body;
mod check;
mod code;
mod encoded;
mod ext;
mod flags;
mod kind;
mod record;
mod seq;
mod serde_with;
mod shared;
mod text;
mod vec;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
