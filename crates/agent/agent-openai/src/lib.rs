#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    agent_openai_err {
        InvalidConfig,
        ClientBuild,
        RequestFailed,
        InvalidResponse,
        Timeout,
        Authentication,
        RateLimited,
        Unavailable,
        Internal
    }
);

pub use config::OpenAiConfig;
#[cfg(feature = "fuzzing")]
pub use provider::fuzz_support;
pub use provider::{OpenAiProvider, model_provider};
mod config;
mod provider;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
