//! Validated settings of one OpenRouter model profile.
use crate::prelude::*;

use agent_http_base::reqwest::Url;
use std::{collections::HashSet, fmt, num::NonZeroU32};
use zeroize::Zeroizing;

pub use routing::{
    DataCollection, FallbackPolicy, MAX_ROUTING_PROVIDERS, MaxPrice, ParameterPolicy,
    ProviderRouting, ProviderRoutingParts, Quantization, RetentionPolicy, RoutingSort, SortBy,
    SortPartition,
};

mod routing;

/// OpenRouter's API base URL; chat and model paths are appended to it.
pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";

/// Most fallback models one profile may list.
pub const MAX_FALLBACK_MODELS: usize = 8;

const MAX_API_KEY_BYTES: usize = 4 * 1024;
const MAX_MODEL_BYTES: usize = 256;
const MAX_BASE_URL_BYTES: usize = 2 * 1024;
const MIN_TEMPERATURE: f32 = 0.0;
const MAX_TEMPERATURE: f32 = 2.0;

/// A reasoning effort level.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ReasoningEffort {
    /// Least reasoning.
    Minimal,
    /// Low effort.
    Low,
    /// The usual amount.
    Medium,
    /// High effort.
    High,
    /// Extra-high effort.
    XHigh,
    /// Most reasoning.
    Max,
}

impl ReasoningEffort {
    pub(crate) const fn wire_name(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }
}

/// How much the model reasons.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Reasoning {
    /// Omit the setting; the model's default applies.
    #[default]
    Default,
    /// Reasoning off (`effort: "none"`).
    Off,
    /// An effort level.
    Effort(ReasoningEffort),
    /// A reasoning token budget (`max_tokens`).
    Budget(NonZeroU32),
}

/// Whether reasoning text is returned.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ReasoningVisibility {
    /// Return reasoning text.
    #[default]
    Shown,
    /// The model reasons but the text is not returned (`exclude: true`).
    Hidden,
}

/// Validated settings of one OpenRouter model profile.
///
/// The API key is zeroized on drop and never appears in `Debug`.
pub struct OpenRouterConfig {
    api_key: Zeroizing<String>,
    model: String,
    base_url: String,
    fallback_models: Vec<String>,
    routing: ProviderRouting,
    reasoning: Reasoning,
    visibility: ReasoningVisibility,
    max_tokens: Option<u32>,
    temperature: Option<f32>,
}

impl OpenRouterConfig {
    /// Creates settings for `model` at [`DEFAULT_BASE_URL`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] for an empty, oversized or
    /// non-printable key or an empty or oversized model. No I/O occurs.
    ///
    /// ```
    /// use hn_code_agent_openrouter::{OpenRouterConfig, Reasoning, ReasoningEffort};
    ///
    /// # fn main() -> Result<(), hn_code_agent_openrouter::Error> {
    /// let config = OpenRouterConfig::try_new("sk-or-v1-test", "anthropic/claude-sonnet-4.5")?
    ///     .with_fallback_models(["openai/gpt-5"])?
    ///     .with_reasoning(Reasoning::Effort(ReasoningEffort::High));
    /// assert_eq!(config.base_url(), "https://openrouter.ai/api/v1");
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_new(api_key: impl Into<String>, model: impl Into<String>) -> Result<Self, Error> {
        let api_key = Zeroizing::new(api_key.into());
        let model = model.into();
        validate_api_key(&api_key)?;
        validate_model(&model)?;
        Ok(Self {
            api_key,
            model,
            base_url: String::from(DEFAULT_BASE_URL),
            fallback_models: Vec::new(),
            routing: ProviderRouting::default(),
            reasoning: Reasoning::Default,
            visibility: ReasoningVisibility::Shown,
            max_tokens: None,
            temperature: None,
        })
    }

    /// Replaces the API base URL, for example for a proxy or a loopback test.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] unless `base_url` is an absolute
    /// HTTP(S) URL with a host and no credentials, query or fragment.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Result<Self, Error> {
        let base_url = base_url.into();
        validate_base_url(&base_url)?;
        self.base_url = base_url;
        Ok(self)
    }

    /// Sets the models tried, in order, when the primary model fails.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] for more than
    /// [`MAX_FALLBACK_MODELS`], an invalid or repeated model, or the primary model.
    pub fn with_fallback_models<I, S>(mut self, models: I) -> Result<Self, Error>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let models: Vec<String> = models.into_iter().map(Into::into).collect();
        if models.len() > MAX_FALLBACK_MODELS {
            return Err(agent_openrouter_err!(
                InvalidConfig,
                "too many fallback models"
            ));
        }
        let mut seen = HashSet::with_capacity(models.len());
        for model in &models {
            validate_model(model)?;
            if *model == self.model || !seen.insert(model.as_str()) {
                return Err(agent_openrouter_err!(
                    InvalidConfig,
                    "fallback models repeat a model"
                ));
            }
        }
        self.fallback_models = models;
        Ok(self)
    }

    /// Sets provider routing.
    #[must_use]
    pub fn with_routing(mut self, routing: ProviderRouting) -> Self {
        self.routing = routing;
        self
    }

    /// Sets how much the model reasons.
    #[must_use]
    pub const fn with_reasoning(mut self, reasoning: Reasoning) -> Self {
        self.reasoning = reasoning;
        self
    }

    /// Sets whether reasoning text is returned.
    #[must_use]
    pub const fn with_reasoning_visibility(mut self, visibility: ReasoningVisibility) -> Self {
        self.visibility = visibility;
        self
    }

    /// Sets a maximum completion token count.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] when `max_tokens` is zero.
    pub fn with_max_tokens(mut self, max_tokens: u32) -> Result<Self, Error> {
        if max_tokens == 0 {
            return Err(agent_openrouter_err!(
                InvalidConfig,
                "max tokens must be nonzero"
            ));
        }
        self.max_tokens = Some(max_tokens);
        Ok(self)
    }

    /// Sets a sampling temperature.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] unless `temperature` is between
    /// 0.0 and 2.0 inclusive.
    pub fn with_temperature(mut self, temperature: f32) -> Result<Self, Error> {
        if !(MIN_TEMPERATURE..=MAX_TEMPERATURE).contains(&temperature) {
            return Err(agent_openrouter_err!(
                InvalidConfig,
                "temperature must be between 0.0 and 2.0"
            ));
        }
        self.temperature = Some(temperature);
        Ok(self)
    }

    pub(crate) fn api_key(&self) -> &str {
        &self.api_key
    }

    /// Returns the primary model.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Returns the API base URL.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Returns the fallback models, in order.
    pub fn fallback_models(&self) -> &[String] {
        &self.fallback_models
    }

    /// Returns provider routing.
    pub const fn routing(&self) -> &ProviderRouting {
        &self.routing
    }

    /// Returns the reasoning setting.
    pub const fn reasoning(&self) -> Reasoning {
        self.reasoning
    }

    /// Returns whether reasoning text is returned.
    pub const fn reasoning_visibility(&self) -> ReasoningVisibility {
        self.visibility
    }

    /// Returns the maximum completion token count, if any.
    pub const fn max_tokens(&self) -> Option<u32> {
        self.max_tokens
    }

    /// Returns the sampling temperature, if any.
    pub const fn temperature(&self) -> Option<f32> {
        self.temperature
    }

    pub(crate) fn chat_completions_url(&self) -> String {
        endpoint_url(&self.base_url, "chat/completions")
    }
}

impl fmt::Debug for OpenRouterConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenRouterConfig")
            .field("api_key", &"[REDACTED]")
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("fallback_models", &self.fallback_models)
            .field("routing", &self.routing)
            .field("reasoning", &self.reasoning)
            .field("visibility", &self.visibility)
            .field("max_tokens", &self.max_tokens)
            .field("temperature", &self.temperature)
            .finish()
    }
}

/// Appends `path` to a validated base URL.
pub(crate) fn endpoint_url(base_url: &str, path: &str) -> String {
    format!("{}/{path}", base_url.trim_end_matches('/'))
}

fn validate_api_key(value: &str) -> Result<(), Error> {
    if value.is_empty() || value.len() > MAX_API_KEY_BYTES {
        return Err(agent_openrouter_err!(InvalidConfig, "api key is invalid"));
    }
    if !value.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
        return Err(agent_openrouter_err!(
            InvalidConfig,
            "api key contains invalid characters"
        ));
    }
    Ok(())
}

fn validate_model(value: &str) -> Result<(), Error> {
    if value.is_empty() || value.len() > MAX_MODEL_BYTES || value.chars().any(char::is_control) {
        return Err(agent_openrouter_err!(InvalidConfig, "model is invalid"));
    }
    Ok(())
}

/// Accepts an absolute HTTP(S) URL with a host and no credentials, query or fragment.
pub(crate) fn validate_base_url(value: &str) -> Result<(), Error> {
    if value.is_empty() || value.len() > MAX_BASE_URL_BYTES {
        return Err(agent_openrouter_err!(InvalidConfig, "base URL is invalid"));
    }
    let parsed = Url::parse(value)
        .map_err(|error| agent_openrouter_err!(InvalidConfig, "base URL is invalid", error))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(agent_openrouter_err!(InvalidConfig, "base URL is invalid"));
    }
    Ok(())
}
