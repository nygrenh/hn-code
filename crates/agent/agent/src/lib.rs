#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    agent_err {
        InvalidRequest,
        InvalidResponse,
        RequestFailed,
        Timeout,
        Authentication,
        RateLimited,
        Unavailable,
        Internal
    }
);

pub use id_base::RequestId;
pub use model::{
    ChatDelta, ChatRequest, ChatResponse, ChatRole, ChatTurn, ChatUsage, ModelProvider,
};
pub use tool::{
    ApprovalPolicy, AutoApprove, ChatOutcome, Tool, ToolActivity, ToolCall, ToolDefinition,
    ToolResult,
};

mod model;
mod tool;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
