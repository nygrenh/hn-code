//! Provider and tool ports of the Tau agent.
//!
//! [`ModelProvider`] streams one model round as [`ModelEvent`]s; [`Tool`] and
//! [`ToolRegistry`] are the only way a model call reaches an effect. Adapters
//! live in other crates; this crate performs no I/O.
//!
//! Error kinds: `Authentication`, `RateLimited` (with the provider's retry
//! hint), `InvalidRequest`, `ContextTooLarge`, `Timeout` (reported by the
//! provider; Tau's own deadlines are the caller's), `Transport` (the connection
//! failed or closed early), `Unavailable` (server-side failure),
//! `InvalidResponse`, `Cancelled` (the caller's token fired; not a failure),
//! `Workspace`, `Process` and `Blobs` (tool ports), `Internal`.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    agent_err {
        Authentication,
        RateLimited { retry_after: Option<std::time::Duration> },
        InvalidRequest,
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

pub use diff::{
    DiffFileSummary, DiffSummary, FileChange, FileDiff, Hunk, Line, LineOp, StructuredDiff,
};
pub use model::{
    BlockIndex, BlockKind, FinishReason, ModelEvent, ModelProvider, ProviderCaps, ReasoningReplay,
    TokenUsage,
};
pub use request::{
    ChatBlock, ChatMessage, ChatRequest, ChatRequestParts, MAX_CHAT_REQUEST_BYTES,
    MAX_TOOLS_PER_REQUEST, ModelCallRef, ProviderCallId, ToolCallRequest,
};
pub use tool::{
    BlobRef, BlobSink, Effect, EffectSet, MAX_TOOL_ARGS_BYTES, MAX_TOOL_ERROR_MESSAGE_BYTES,
    MAX_TOOL_PREVIEW_BYTES, MAX_TOOL_SUMMARY_BYTES, OutputKind, PolicySubject, StaticToolRegistry,
    Tool, ToolArgs, ToolContext, ToolDeadlines, ToolDescriptor, ToolName, ToolOutcome, ToolPorts,
    ToolRegistry, ToolStatus,
};

mod diff;
mod model;
mod request;
mod tool;

pub mod prelude;

pub mod re_exports;
