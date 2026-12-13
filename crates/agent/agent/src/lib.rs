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
pub use detail::{MAX_PROVIDER_DETAIL_BYTES, ProviderDetail};
pub use diff::{
    DiffFileSummary, DiffSummary, FileChange, FileDiff, Hunk, Line, LineOp, StructuredDiff,
};
pub use local_model::{LocalModel, MAX_LOCAL_MODELS};
pub use model::{
    BlockIndex, BlockKind, FinishReason, ModelEvent, ModelProvider, ProviderCaps, ReasoningReplay,
    TokenUsage,
};
pub use replay::{MAX_REPLAY_STATE_BYTES, ReplayFormat, ReplayState};
pub use request::{
    ChatBlock, ChatMessage, ChatRequest, ChatRequestParts, MAX_CHAT_REQUEST_BYTES,
    MAX_TOOLS_PER_REQUEST, ModelCallRef, ProviderCallId, ToolCallRequest,
};
pub use served::{MAX_SERVED_MODEL_BYTES, MAX_SERVED_PROVIDER_BYTES, ServedModel, ServedProvider};
pub use tool::{
    BlobRef, BlobSink, Effect, EffectSet, MAX_TOOL_ARGS_BYTES, MAX_TOOL_ERROR_MESSAGE_BYTES,
    MAX_TOOL_PREVIEW_BYTES, MAX_TOOL_SUMMARY_BYTES, OutputKind, PolicySubject, StaticToolRegistry,
    Tool, ToolArgs, ToolContext, ToolDeadlines, ToolDescriptor, ToolName, ToolOutcome, ToolPorts,
    ToolRegistry, ToolStatus,
};

// Declared first so its macros are in scope for the modules below.
#[macro_use]
mod text;

mod catalog;
mod detail;
mod diff;
mod local_model;
mod model;
mod replay;
mod request;
mod served;
mod tool;

pub mod prelude;

pub mod re_exports;
