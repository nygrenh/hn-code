//! Provider and tool ports of the hn-code agent.
//!
//! [`ModelProvider`] streams one model round as [`ModelEvent`]s; [`Tool`] and
//! [`ToolRegistry`] are the only way a model call reaches an effect;
//! [`ModelCatalogSource`] lists a provider's models. Adapters live in other
//! crates; this crate performs no I/O. A provider's own error text travels
//! only as a [`ProviderDetail`] in an error's source chain.
//!
//! Error kinds: `Authentication`, `Billing` (the provider account cannot pay
//! for the request), `RateLimited` (with the provider's retry
//! hint), `InvalidRequest`, `ModelUnavailable` (no endpoint for the model
//! that this account may use), `ContextTooLarge`, `Timeout` (reported by the
//! provider; hn-code's own deadlines are the caller's), `Transport` (the
//! connection failed or closed early), `Unavailable` (server-side failure),
//! `InvalidResponse`, `Cancelled` (the caller's token fired; not a failure),
//! `Workspace`, `Process` and `Blobs` (tool ports), `Internal`.
//! A script's file request fails with a [`FileError`] instead, which the script may catch.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    agent_err {
        Authentication,
        Billing,
        RateLimited { retry_after: Option<std::time::Duration> },
        InvalidRequest,
        ModelUnavailable,
        ContextTooLarge,
        Timeout,
        Transport,
        Unavailable,
        InvalidResponse,
        Cancelled,
        Workspace,
        Process,
        Blobs,
        Internal
    }
);

pub use catalog::{
    CatalogDate, CatalogModelId, CatalogModelName, MAX_CATALOG_MODEL_ID_BYTES,
    MAX_CATALOG_MODEL_NAME_BYTES, MAX_CATALOG_MODELS, Modality, ModalitySet, ModelCatalog,
    ModelCatalogSource, ModelDescriptor, ModelParam, ModelPricing, ReasoningEffortName,
    ReasoningEfforts, ReasoningSupport, SupportedParams,
};
pub use delegated::{
    BranchReads, ByteRange, CallIdPrefix, CallQuery, CallRow, CallState, CallableSet, CancelReason,
    CaptureState, CorrelationKey, DelegatedTool, Dispatch, FORM_HEAD, FORM_LINE, Hold, KEPT_PREFIX,
    KeptCall, KeptResult, MAX_RANGE_BYTES, MAX_SCRIPT_OUTPUT_BYTES, MAX_SCRIPT_SOURCE_BYTES,
    MAX_SCRIPT_TIMEOUT, MAX_STORE_KEY_BYTES, MAX_STORE_VALUE_BYTES, OutputCapture, OutputWrite,
    RangeRead, ScriptContext, ScriptOptions, ScriptOutput, ScriptPorts, ScriptProposals,
    ScriptReport, ScriptSource, ScriptStore, ScriptWork, SourceSpan, StoreKey, StoreOp, StoreValue,
    SubCallOutcome, SubCallRequest, SubCallStatus, SubCallTicket, SubCalls, ToolComposition,
};
pub use detail::{MAX_PROVIDER_DETAIL_BYTES, ProviderDetail};
pub use diff::{
    DiffFileSummary, DiffSummary, FileChange, FileDiff, Hunk, Line, LineOp, StructuredDiff,
};
pub use files::{
    FileAccess, FileCounts, FileData, FileError, FileErrorKind, FileForm, FileKind, FilePlace,
    FileReply, FileRequest, FileStat, FileTree, MAX_TREE_ENTRIES, ReadLedger, ScanRequest,
    ScratchChange, ScriptFiles, ScriptFolders, Sighting, Standing, TreeEntry, TreeFolder,
};
pub use local_model::{LocalModel, MAX_LOCAL_MODELS};
pub use model::{
    BlockIndex, BlockKind, FinishReason, ModelEvent, ModelProvider, ProviderCaps, ReasoningReplay,
    TokenUsage,
};
pub use replay::{MAX_REPLAY_STATE_BYTES, ReplayFormat, ReplayState};
pub use request::{
    ChatBlock, ChatMessage, ChatRequest, ChatRequestParts, MAX_CHAT_REQUEST_BYTES,
    MAX_TOOLS_PER_REQUEST, ModelCallRef, OutputRoom, ProviderCallId, ToolCallRequest,
};
pub use served::{MAX_SERVED_MODEL_BYTES, MAX_SERVED_PROVIDER_BYTES, ServedModel, ServedProvider};
pub use tool::{
    BlobRef, BlobSink, BodyKind, CallExecutor, Effect, EffectSet, Entry, FieldDecl, FieldType,
    FieldValue, ItemType, MAX_RESULT_FIELD_NAME_BYTES, MAX_RESULT_FIELD_TEXT_BYTES,
    MAX_RESULT_FIELDS, MAX_RESULT_INLINE_BYTES, MAX_RESULT_LIST_ITEMS, MAX_RESULT_REASON_BYTES,
    MAX_RESULT_STRUCTURE_BYTES, MAX_SIGNATURE_FIELDS, MAX_TOOL_ARGS_BYTES,
    MAX_TOOL_ERROR_MESSAGE_BYTES, MAX_TOOL_PREVIEW_BYTES, MAX_TOOL_SUMMARY_BYTES, OperationEnd,
    OperationGuard, OperationKind, OperationLedger, OperationRecord, OperationRequest,
    OperationSupervisor, OutputHandle, OutputKind, PolicySubject, Prepared, Presence,
    RUN_SCRIPT_NAME, RawOutput, RecordDecl, Records, ResultBody, ScriptResult, StaticToolRegistry,
    Tool, ToolArgs, ToolClass, ToolContext, ToolDeadlines, ToolDescriptor, ToolName, ToolOutcome,
    ToolPorts, ToolRegistry, ToolSignature, ToolStatus, Truncation,
};

// Declared first so its macros are in scope for the modules below.
#[macro_use]
mod text;

mod catalog;
mod delegated;
mod detail;
mod diff;
mod files;
mod local_model;
mod model;
mod replay;
mod request;
mod served;
mod tool;

pub mod prelude;

pub mod re_exports;
