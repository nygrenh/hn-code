//! Streaming [`agent::ModelProvider`] over OpenAI-compatible chat completions.
//!
//! Deadlines are the caller's: `provider_first_event`, `provider_idle` and
//! `provider_call_max` wrap the returned stream. The adapter sets no HTTP
//! timeout and does not retry.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    agent_openai_err {
        InvalidConfig,
        ClientBuild,
        InvalidRequest,
        ModelUnavailable,
        ContextTooLarge,
        InvalidResponse,
        Timeout,
        Transport,
        Authentication,
        Billing,
        RateLimited { retry_after: Option<std::time::Duration> },
        Unavailable,
        Cancelled,
        Internal
    }
);

pub use config::{OpenAiConfig, ReasoningEffort};
pub use provider::{OpenAiProvider, model_provider, probe_local_models};

mod assemble;
mod config;
mod provider;
mod status;
mod wire;

#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzz_support;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
