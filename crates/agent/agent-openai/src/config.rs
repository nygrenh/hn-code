use crate::prelude::*;

use std::{fmt, time::Duration};

const MAX_API_KEY_BYTES: usize = 4 * 1024;
const MAX_MODEL_BYTES: usize = 256;
const MAX_BASE_URL_BYTES: usize = 2 * 1024;
const MAX_SYSTEM_PROMPT_BYTES: usize = 32 * 1024;
const OPENAI_BASE_URL: &str = "https://api.openai.com";
const OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api";
const MIN_TIMEOUT: Duration = Duration::from_millis(1);
const MAX_TIMEOUT: Duration = Duration::from_secs(120);
const MIN_TEMPERATURE: f32 = 0.0;
const MAX_TEMPERATURE: f32 = 2.0;

/// Validated settings for the OpenAI-compatible chat-completions endpoint.
pub struct OpenAiConfig {
    api_key: String,
    model: String,
    base_url: String,
    timeout: Duration,
    max_tokens: Option<u32>,
    temperature: Option<f32>,
    system_prompt: Option<String>,
}

impl OpenAiConfig {
    /// Creates settings with the official OpenAI API base URL.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] for invalid or oversized values,
    /// or for a timeout outside the finite one-millisecond to two-minute range.
    /// No external I/O or background work occurs, and no partially validated
    /// configuration is returned on error.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for arbitrary string inputs or
    /// durations.
    ///
    /// # Example
    ///
    /// ```
    /// use std::time::Duration;
    /// use tau_agent_openai::OpenAiConfig;
    ///
    /// # fn main() -> Result<(), tau_agent_openai::Error> {
    /// let config = OpenAiConfig::try_new("sk-test-key", "gpt-4o-mini", Duration::from_secs(30))?;
    /// assert_eq!(config.model(), "gpt-4o-mini");
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_new(
        api_key: impl Into<String>,
        model: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, Error> {
        Self::try_new_with_base_url(api_key, model, None::<String>, timeout)
    }

    /// Creates settings for OpenRouter's OpenAI-compatible API.
    ///
    /// This constructor fixes the endpoint to OpenRouter's API base while the
    /// provider adds its required `/v1/chat/completions` path. Use this rather
    /// than [`Self::try_new_with_base_url`] with OpenRouter's documented
    /// `/api/v1` URL, which would otherwise duplicate the version path.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] for invalid or oversized values,
    /// or for a timeout outside the finite one-millisecond to two-minute range.
    /// No external I/O or background work occurs, and no partially validated
    /// configuration is returned on error.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for arbitrary string inputs or
    /// durations.
    ///
    /// # Example
    ///
    /// ```
    /// use std::time::Duration;
    /// use tau_agent_openai::OpenAiConfig;
    ///
    /// # fn main() -> Result<(), tau_agent_openai::Error> {
    /// let config = OpenAiConfig::try_new_openrouter(
    ///     "sk-or-v1-test-key",
    ///     "openai/gpt-4o-mini",
    ///     Duration::from_secs(30),
    /// )?;
    /// assert_eq!(config.base_url(), "https://openrouter.ai/api");
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_new_openrouter(
        api_key: impl Into<String>,
        model: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, Error> {
        Self::try_new_with_base_url(api_key, model, Some(OPENROUTER_BASE_URL), timeout)
    }

    /// Creates settings for an OpenAI-compatible HTTP(S) endpoint.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] for invalid or oversized values.
    /// This constructor performs no external I/O.
    /// The timeout is retained as the per-request HTTP timeout; callers own
    /// any larger overall completion deadline and cancellation policy.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for arbitrary string inputs or
    /// durations.
    ///
    /// # Example
    ///
    /// ```
    /// use std::time::Duration;
    /// use tau_agent_openai::OpenAiConfig;
    ///
    /// # fn main() -> Result<(), tau_agent_openai::Error> {
    /// let config = OpenAiConfig::try_new_with_base_url(
    ///     "sk-test-key",
    ///     "gpt-4o-mini",
    ///     Some("https://api.example.com"),
    ///     Duration::from_secs(30),
    /// )?;
    /// assert_eq!(config.base_url(), "https://api.example.com");
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_new_with_base_url(
        api_key: impl Into<String>,
        model: impl Into<String>,
        base_url: Option<impl Into<String>>,
        timeout: Duration,
    ) -> Result<Self, Error> {
        let api_key = api_key.into();
        let model = model.into();
        let base_url = base_url
            .map(Into::into)
            .unwrap_or_else(|| String::from(OPENAI_BASE_URL));
        validate_api_key(&api_key)?;
        validate_nonempty_bounded(&model, MAX_MODEL_BYTES, "model")?;
        validate_base_url(&base_url)?;
        validate_openrouter_base_url(&base_url)?;
        if timeout < MIN_TIMEOUT || timeout > MAX_TIMEOUT {
            return Err(agent_openai_err!(
                InvalidConfig,
                "timeout must be between one millisecond and two minutes",
            ));
        }
        Ok(Self {
            api_key,
            model,
            base_url,
            timeout,
            max_tokens: None,
            temperature: None,
            system_prompt: None,
        })
    }

    /// Sets a maximum completion token count sent with every request.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] when `max_tokens` is zero.
    ///
    /// # Example
    ///
    /// ```
    /// use std::time::Duration;
    /// use tau_agent_openai::OpenAiConfig;
    ///
    /// # fn main() -> Result<(), tau_agent_openai::Error> {
    /// let config = OpenAiConfig::try_new("sk-test-key", "gpt-4o-mini", Duration::from_secs(30))?
    ///     .with_max_tokens(512)?
    ///     .with_temperature(0.7)?
    ///     .with_system_prompt("be terse")?;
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

    /// Sets a system prompt prepended to every request's messages.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] when `system_prompt` is empty or
    /// exceeds 32 KiB in UTF-8 bytes.
    pub fn with_system_prompt(mut self, system_prompt: impl Into<String>) -> Result<Self, Error> {
        let system_prompt = system_prompt.into();
        validate_nonempty_bounded(&system_prompt, MAX_SYSTEM_PROMPT_BYTES, "system prompt")?;
        self.system_prompt = Some(system_prompt);
        Ok(self)
    }

    pub(crate) fn api_key(&self) -> &str {
        &self.api_key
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

    /// Returns the request timeout.
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Returns the configured maximum completion token count, if any.
    pub const fn max_tokens(&self) -> Option<u32> {
        self.max_tokens
    }

    /// Returns the configured sampling temperature, if any.
    pub const fn temperature(&self) -> Option<f32> {
        self.temperature
    }

    /// Returns the configured system prompt, if any.
    pub fn system_prompt(&self) -> Option<&str> {
        self.system_prompt.as_deref()
    }
}

impl fmt::Debug for OpenAiConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenAiConfig")
            .field("api_key", &"[REDACTED]")
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("timeout", &self.timeout)
            .field("max_tokens", &self.max_tokens)
            .field("temperature", &self.temperature)
            .field(
                "system_prompt_bytes",
                &self.system_prompt.as_ref().map(String::len),
            )
            .finish()
    }
}

fn validate_api_key(value: &str) -> Result<(), Error> {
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

fn validate_base_url(value: &str) -> Result<(), Error> {
    validate_nonempty_bounded(value, MAX_BASE_URL_BYTES, "base URL")?;
    let parsed = reqwest::Url::parse(value)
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
    Ok(())
}

fn validate_openrouter_base_url(value: &str) -> Result<(), Error> {
    let parsed = reqwest::Url::parse(value)
        .map_err(|error| agent_openai_err!(InvalidConfig, "base URL is invalid", error))?;
    if parsed.host_str().is_some_and(|host| {
        host.trim_end_matches('.')
            .eq_ignore_ascii_case("openrouter.ai")
    }) && matches!(parsed.path(), "/api/v1" | "/api/v1/")
    {
        return Err(agent_openai_err!(
            InvalidConfig,
            "use the OpenRouter configuration constructor",
        ));
    }
    Ok(())
}
