#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    agent_openai_err {
        InvalidConfig,
        ClientBuild,
        Internal
    }
);

mod config;
mod provider;

pub use config::OpenAiConfig;
pub use provider::{OpenAiProvider, model_provider};

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
