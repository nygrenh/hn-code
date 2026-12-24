use crate::prelude::*;

use agent_http_base::reqwest::Url;
use id_base::ServerAddress;
use std::fmt;
use zeroize::Zeroizing;

const MAX_API_KEY_BYTES: usize = 4 * 1024;
const MAX_MODEL_BYTES: usize = 256;
const MAX_BASE_URL_BYTES: usize = 2 * 1024;
const OPENAI_BASE_URL: &str = "https://api.openai.com";
const MIN_TEMPERATURE: f32 = 0.0;
const MAX_TEMPERATURE: f32 = 2.0;

/// How hard a reasoning model thinks.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ReasoningEffort {
    /// No reasoning.
    None,
    /// Barely any reasoning.
    Minimal,
    /// Little reasoning.
    Low,
    /// The usual amount.
    Medium,
    /// Most reasoning.
    High,
    /// Very high reasoning effort.
    XHigh,
    /// Maximum reasoning effort.
    Max,
}

impl ReasoningEffort {
    pub(crate) const fn wire_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }
}

/// Validated settings of one model profile for an OpenAI-compatible endpoint.
///
/// The API key is zeroized on drop and never appears in `Debug`.
pub struct OpenAiConfig {
    api_key: Option<Zeroizing<String>>,
    model: String,
    base_url: String,
    self_hosted: bool,
    max_tokens: Option<u32>,
    temperature: Option<f32>,
    reasoning_effort: Option<ReasoningEffort>,
}

impl OpenAiConfig {
    /// Creates settings with the official OpenAI API base URL.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] for invalid or oversized values.
    /// No I/O occurs.
    ///
    /// # Example
    ///
    /// ```
    /// use hn_code_agent_openai::OpenAiConfig;
    ///
    /// # fn main() -> Result<(), hn_code_agent_openai::Error> {
    /// let config = OpenAiConfig::try_new("sk-test-key", "gpt-4o-mini")?;
    /// assert_eq!(config.model(), "gpt-4o-mini");
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_new(api_key: impl Into<String>, model: impl Into<String>) -> Result<Self, Error> {
        Self::try_new_with_base_url(api_key, model, None::<String>)
    }

    /// Creates settings for an OpenAI-compatible HTTP(S) endpoint.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] for invalid or oversized values.
    /// No I/O occurs.
    ///
    /// # Example
    ///
    /// ```
    /// use hn_code_agent_openai::OpenAiConfig;
    ///
    /// # fn main() -> Result<(), hn_code_agent_openai::Error> {
    /// let config = OpenAiConfig::try_new_with_base_url(
    ///     "sk-test-key",
    ///     "gpt-4o-mini",
    ///     Some("https://api.example.com"),
    /// )?;
    /// assert_eq!(config.base_url(), "https://api.example.com");
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_new_with_base_url(
        api_key: impl Into<String>,
        model: impl Into<String>,
        base_url: Option<impl Into<String>>,
    ) -> Result<Self, Error> {
        let base_url = base_url
            .map(Into::into)
            .unwrap_or_else(|| String::from(OPENAI_BASE_URL));
        Self::from_parts(Some(Zeroizing::new(api_key.into())), model.into(), base_url)
    }

    /// Creates settings for an endpoint that does not require an API key.
    ///
    /// # Errors
    /// Returns `InvalidConfig` for invalid model or endpoint values. No I/O occurs.
    ///
    /// # Panics
    /// Does not panic.
    pub fn try_new_without_api_key(
        model: impl Into<String>,
        base_url: impl Into<String>,
    ) -> Result<Self, Error> {
        Self::from_parts(None, model.into(), base_url.into())
    }

    fn from_parts(
        api_key: Option<Zeroizing<String>>,
        model: String,
        base_url: String,
    ) -> Result<Self, Error> {
        if let Some(key) = &api_key {
            validate_api_key(key)?;
        }
        validate_nonempty_bounded(&model, MAX_MODEL_BYTES, "model")?;
        let address = ServerAddress::of_url(parse_base_url(&base_url)?.as_str())
            .map_err(|error| agent_openai_err!(InvalidConfig, "base URL is invalid", error))?;
        Ok(Self {
            self_hosted: address.is_private(),
            api_key,
            model,
            base_url,
            max_tokens: None,
            temperature: None,
            reasoning_effort: None,
        })
    }

    /// Sets a maximum completion token count sent with every request.
    ///
    /// Without one, a self-hosted server gets [`ChatRequest::output_room`] instead.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] when `max_tokens` is zero.
    ///
    /// # Example
    ///
    /// ```
    /// use hn_code_agent_openai::{OpenAiConfig, ReasoningEffort};
    ///
    /// # fn main() -> Result<(), hn_code_agent_openai::Error> {
    /// let config = OpenAiConfig::try_new("sk-test-key", "gpt-4o-mini")?
    ///     .with_max_tokens(512)?
    ///     .with_temperature(0.7)?
    ///     .with_reasoning_effort(ReasoningEffort::Low);
    /// assert_eq!(config.max_tokens(), Some(512));
    /// # Ok(())
    /// # }
    /// ```
    pub fn with_max_tokens(mut self, max_tokens: u32) -> Result<Self, Error> {
        if max_tokens == 0 {
            return Err(agent_openai_err!(
                InvalidConfig,
                "max tokens must be nonzero"
            ));
        }
        self.max_tokens = Some(max_tokens);
        Ok(self)
    }

    /// Sets a sampling temperature sent with every request.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] when `temperature` is not a
    /// finite value between 0.0 and 2.0 inclusive.
    pub fn with_temperature(mut self, temperature: f32) -> Result<Self, Error> {
        if !(MIN_TEMPERATURE..=MAX_TEMPERATURE).contains(&temperature) {
            return Err(agent_openai_err!(
                InvalidConfig,
                "temperature must be between 0.0 and 2.0",
            ));
        }
        self.temperature = Some(temperature);
        Ok(self)
    }

    /// Sets the reasoning effort sent with every request.
    #[must_use]
    pub const fn with_reasoning_effort(mut self, effort: ReasoningEffort) -> Self {
        self.reasoning_effort = Some(effort);
        self
    }

    pub(crate) fn api_key(&self) -> Option<&str> {
        self.api_key.as_ref().map(|key| key.as_str())
    }

    /// Returns the configured model name.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Returns the configured endpoint base URL.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub(crate) fn chat_completions_url(&self) -> String {
        let base_url = self.base_url.trim_end_matches('/');
        if base_url.ends_with("/v1") {
            format!("{base_url}/chat/completions")
        } else {
            format!("{base_url}/v1/chat/completions")
        }
    }

    /// Returns the configured maximum completion token count, if any.
    pub const fn max_tokens(&self) -> Option<u32> {
        self.max_tokens
    }

    /// The `max_tokens` one request sends: the configured limit, else for a self-hosted
    /// server the room left in the window. Such servers may default to a small limit;
    /// hosted services default to the model's own and may refuse a larger value.
    pub(crate) fn request_max_tokens(&self, request: &ChatRequest) -> Option<u32> {
        let room = request.output_room().filter(|_| self.self_hosted);
        self.max_tokens.or(room.map(agent::OutputRoom::get))
    }

    /// Returns the configured sampling temperature, if any.
    pub const fn temperature(&self) -> Option<f32> {
        self.temperature
    }

    /// Returns the configured reasoning effort, if any.
    pub const fn reasoning_effort(&self) -> Option<ReasoningEffort> {
        self.reasoning_effort
    }
}

impl fmt::Debug for OpenAiConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenAiConfig")
            .field("api_key", &"[REDACTED]")
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("max_tokens", &self.max_tokens)
            .field("temperature", &self.temperature)
            .field("reasoning_effort", &self.reasoning_effort)
            .finish()
    }
}

pub(crate) fn validate_api_key(value: &str) -> Result<(), Error> {
    validate_nonempty_bounded(value, MAX_API_KEY_BYTES, "api key")?;
    if !value.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
        return Err(agent_openai_err!(
            InvalidConfig,
            "api key contains invalid characters",
        ));
    }
    Ok(())
}

fn validate_nonempty_bounded(value: &str, max: usize, label: &str) -> Result<(), Error> {
    if value.is_empty() {
        return Err(agent_openai_err!(
            InvalidConfig,
            format!("{label} is empty")
        ));
    }
    if value.len() > max {
        return Err(agent_openai_err!(
            InvalidConfig,
            format!("{label} is too large")
        ));
    }
    Ok(())
}

pub(crate) fn parse_base_url(value: &str) -> Result<Url, Error> {
    validate_nonempty_bounded(value, MAX_BASE_URL_BYTES, "base URL")?;
    let parsed = Url::parse(value)
        .map_err(|error| agent_openai_err!(InvalidConfig, "base URL is invalid", error))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(agent_openai_err!(InvalidConfig, "base URL is invalid"));
    }
    Ok(parsed)
}
