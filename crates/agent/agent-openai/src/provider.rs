use crate::prelude::*;

use futures_util::StreamExt;
use reqwest::{Client, StatusCode, header};
use std::{error::Error as StdError, fmt, sync::Arc, time::Duration};

const MAX_RESPONSE_BYTES: usize = 256 * 1024;
pub(crate) const MAX_ATTEMPTS: u32 = 3;
pub(crate) const RETRY_BACKOFF: [Duration; 2] =
    [Duration::from_millis(200), Duration::from_millis(800)];

/// A bounded, non-streaming OpenAI chat-completions provider.
///
/// Each completion uses the configured finite HTTP request timeout and
/// retries a bounded number of times on transient failures (timeout, rate
/// limiting, server unavailability), with a fixed backoff between attempts.
/// No work is detached: retries live inside the returned future, so dropping
/// it (e.g. an overall deadline elsewhere) stops mid-retry and leaves no
/// Tau-local partial commit.
///
/// The adapter maps transport, HTTP status, response-size, decoding, and
/// response-validation failures to its local error categories before
/// translating them to the provider-neutral error contract. Available source
/// chains are retained while user-facing messages remain safe for provider
/// responses.
pub struct OpenAiProvider {
    config: OpenAiConfig,
    client: Client,
}

impl OpenAiProvider {
    /// Builds a provider from validated settings.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ClientBuild`] if the local HTTP client cannot be
    /// constructed. The configuration is retained only on success; no request
    /// is made and no background work is started on failure.
    /// The configured timeout applies to each HTTP request made by a later
    /// completion; this constructor itself performs no blocking I/O.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for a validated [`OpenAiConfig`].
    pub fn new(config: OpenAiConfig) -> Result<Self, Error> {
        let client = Client::builder()
            .timeout(config.timeout())
            .build()
            .map_err(|error| {
                agent_openai_err!(ClientBuild, "failed to build HTTP client", error)
            })?;
        Ok(Self { config, client })
    }

    /// Returns the provider settings without exposing the API key.
    pub fn config(&self) -> &OpenAiConfig {
        &self.config
    }
}

impl fmt::Debug for OpenAiProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenAiProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Constructs an [`Arc`] suitable for injection as a model provider.
///
/// # Errors
///
/// Returns [`ErrorKind::ClientBuild`] if the local HTTP client cannot be
/// constructed. No request is made and no background work is started on
/// failure.
/// The returned provider uses the configuration's finite HTTP timeout and
/// has no partially initialized state on error. This function performs no
/// blocking I/O; the caller owns any overall deadline and cancellation policy
/// for completion.
///
/// # Panics
///
/// This function does not panic for a validated [`OpenAiConfig`].
pub fn model_provider(config: OpenAiConfig) -> Result<Arc<dyn ModelProvider>, Error> {
    Ok(Arc::new(OpenAiProvider::new(config)?))
}

impl ModelProvider for OpenAiProvider {
    fn complete<'a>(
        &'a self,
        request: ChatRequest,
    ) -> base::BoxFuture<'a, Result<ChatResponse, agent::Error>> {
        Box::pin(async move { self.complete_inner(request).await.map_err(translate_error) })
    }
}

impl OpenAiProvider {
    async fn complete_inner(&self, request: ChatRequest) -> Result<ChatResponse, Error> {
        let mut attempt = 1;
        loop {
            match self.attempt_once(&request).await {
                Ok(response) => return Ok(response),
                Err(error) if attempt < MAX_ATTEMPTS && is_retryable(error.kind()) => {
                    if let Some(backoff) = RETRY_BACKOFF.get((attempt - 1) as usize) {
                        tokio::time::sleep(*backoff).await;
                    }
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    async fn attempt_once(&self, request: &ChatRequest) -> Result<ChatResponse, Error> {
        let url = format!(
            "{}/v1/chat/completions",
            self.config.base_url().trim_end_matches('/')
        );
        let messages = self
            .config
            .system_prompt()
            .map(|system_prompt| Message {
                role: "system",
                content: system_prompt,
            })
            .into_iter()
            .chain(request.history().iter().map(|turn| Message {
                role: role_str(turn.role()),
                content: turn.content(),
            }))
            .chain(std::iter::once(Message {
                role: "user",
                content: request.content(),
            }))
            .collect();
        let body = RequestBody {
            model: self.config.model(),
            messages,
            max_tokens: self.config.max_tokens(),
            temperature: self.config.temperature(),
        };
        let response = self
            .client
            .post(url)
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", self.config.api_key()),
            )
            .json(&body)
            .send()
            .await
            .map_err(map_request_error)?;
        let status = response.status();
        let bytes = collect_bounded(response).await.map_err(|error| {
            agent_openai_err!(RequestFailed, "failed to read provider response", error)
        })?;
        if !status.is_success() {
            return Err(status_error(status));
        }
        let decoded: ResponseBody = json_base::serde_json::from_slice(&bytes).map_err(|error| {
            agent_openai_err!(InvalidResponse, "provider response is malformed", error)
        })?;
        if decoded.choices.len() != 1 {
            return Err(agent_openai_err!(
                InvalidResponse,
                "provider response is ambiguous",
            ));
        }
        let content = decoded
            .choices
            .into_iter()
            .next()
            .and_then(|choice| choice.message.content)
            .ok_or_else(|| agent_openai_err!(InvalidResponse, "provider response has no text",))?;
        let response = agent::ChatResponse::try_new(content).map_err(|error| {
            agent_openai_err!(InvalidResponse, "provider response text is invalid", error)
        })?;
        Ok(match decoded.usage {
            Some(usage) => response.with_usage(agent::ChatUsage {
                prompt_tokens: usage.prompt_tokens,
                completion_tokens: usage.completion_tokens,
                total_tokens: usage.total_tokens,
            }),
            None => response,
        })
    }
}

const fn is_retryable(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::Timeout | ErrorKind::RateLimited | ErrorKind::Unavailable
    )
}

async fn collect_bounded(response: reqwest::Response) -> Result<Vec<u8>, error_base::BoxError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return Err(Box::new(ResponseTooLarge));
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| Box::new(error) as error_base::BoxError)?;
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(Box::new(ResponseTooLarge));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

const fn role_str(role: ChatRole) -> &'static str {
    match role {
        ChatRole::User => "user",
        ChatRole::Assistant => "assistant",
    }
}

fn map_request_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        agent_openai_err!(Timeout, "provider request failed", error)
    } else {
        agent_openai_err!(RequestFailed, "provider request failed", error)
    }
}

fn status_error(status: StatusCode) -> Error {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            agent_openai_err!(Authentication, "provider authentication failed")
        }
        StatusCode::TOO_MANY_REQUESTS => {
            agent_openai_err!(RateLimited, "provider rate limit exceeded")
        }
        StatusCode::REQUEST_TIMEOUT => agent_openai_err!(Timeout, "provider request timed out"),
        status if status.is_server_error() => {
            agent_openai_err!(Unavailable, "provider is unavailable")
        }
        _ => agent_openai_err!(RequestFailed, "provider request failed"),
    }
}

fn translate_error(error: Error) -> agent::Error {
    let kind = match error.kind() {
        ErrorKind::InvalidResponse => agent::ErrorKind::InvalidResponse,
        ErrorKind::Timeout => agent::ErrorKind::Timeout,
        ErrorKind::Authentication => agent::ErrorKind::Authentication,
        ErrorKind::RateLimited => agent::ErrorKind::RateLimited,
        ErrorKind::Unavailable => agent::ErrorKind::Unavailable,
        ErrorKind::RequestFailed | ErrorKind::ClientBuild => agent::ErrorKind::RequestFailed,
        ErrorKind::InvalidConfig | ErrorKind::Internal => agent::ErrorKind::Internal,
    };
    let message = error.message().to_owned();
    error_base::translate(error, kind, message)
}

#[derive(Debug)]
struct ResponseTooLarge;

impl fmt::Display for ResponseTooLarge {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("provider response is too large")
    }
}

impl StdError for ResponseTooLarge {}

#[derive(serde::Serialize)]
struct RequestBody<'a> {
    model: &'a str,
    messages: Vec<Message<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
}

#[derive(serde::Serialize)]
struct Message<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(serde::Deserialize)]
struct ResponseBody {
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(serde::Deserialize)]
struct Usage {
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
}

#[derive(serde::Deserialize)]
struct Choice {
    message: ResponseMessage,
}

#[derive(serde::Deserialize)]
struct ResponseMessage {
    content: Option<String>,
}
