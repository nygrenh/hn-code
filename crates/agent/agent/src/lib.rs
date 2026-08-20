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

mod model;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
