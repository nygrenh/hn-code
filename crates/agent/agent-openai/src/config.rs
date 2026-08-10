use crate::prelude::*;

use std::{fmt, time::Duration};

const MAX_API_KEY_BYTES: usize = 4 * 1024;
const MAX_MODEL_BYTES: usize = 256;
const MAX_BASE_URL_BYTES: usize = 2 * 1024;
const MIN_TIMEOUT: Duration = Duration::from_millis(1);
const MAX_TIMEOUT: Duration = Duration::from_secs(120);

/// Validated settings for the OpenAI-compatible chat-completions endpoint.
pub struct OpenAiConfig {
    api_key: String,
    model: String,
    base_url: String,
    timeout: Duration,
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
    pub fn try_new(
        api_key: impl Into<String>,
        model: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, Error> {
        Self::try_new_with_base_url(api_key, model, None::<String>, timeout)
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
            .unwrap_or_else(|| String::from("https://api.openai.com"));
        validate_api_key(&api_key)?;
        validate_nonempty_bounded(&model, MAX_MODEL_BYTES, "model")?;
        validate_base_url(&base_url)?;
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
        })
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

    /// Returns the request timeout.
    pub const fn timeout(&self) -> Duration {
        self.timeout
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
