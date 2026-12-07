//! OpenRouter adapter: a streaming [`agent::ModelProvider`] over OpenRouter
//! chat completions and an [`agent::ModelCatalogSource`] over its model list.
//!
//! - [`OpenRouterConfig`]: validated profile settings, including model
//!   fallbacks, [`ProviderRouting`] and [`Reasoning`].
//! - [`OpenRouterProvider`]: streams rounds with reasoning text, merged
//!   `reasoning_details` replay state, served model and usage with cost.
//! - [`OpenRouterCatalog`]: an unauthenticated, size-bounded `GET /models`.
//!
//! Deadlines are the caller's: the adapter sets no HTTP timeout and never
//! retries. Redirects are not followed, so the key reaches only the
//! configured endpoint.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    agent_openrouter_err {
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

pub use catalog::{MAX_CATALOG_BODY_BYTES, OpenRouterCatalog, model_catalog_source};
pub use config::{
    DEFAULT_BASE_URL, DataCollection, FallbackPolicy, MAX_FALLBACK_MODELS, MAX_ROUTING_PROVIDERS,
    MaxPrice, OpenRouterConfig, ParameterPolicy, ProviderRouting, ProviderRoutingParts,
    Quantization, Reasoning, ReasoningEffort, ReasoningVisibility, RetentionPolicy, RoutingSort,
    SortBy, SortPartition,
};
pub use provider::{OpenRouterProvider, model_provider};

mod assemble;
mod catalog;
mod config;
mod details;
mod errors;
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
