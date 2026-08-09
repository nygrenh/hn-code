use crate::prelude::*;

use futures_util::StreamExt;
use reqwest::{Client, StatusCode, header};
use std::{error::Error as StdError, fmt, sync::Arc};

const MAX_RESPONSE_BYTES: usize = 256 * 1024;

/// A bounded, non-streaming OpenAI chat-completions provider.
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
    /// constructed. Completion cancellation occurs when its returned future is
    /// dropped; this provider does not detach work or retry requests.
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
/// constructed. No request is made.
pub fn model_provider(config: OpenAiConfig) -> Result<Arc<dyn ModelProvider>, Error> {
    Ok(Arc::new(OpenAiProvider::new(config)?))
}

impl ModelProvider for OpenAiProvider {
    fn complete<'a>(
        &'a self,
        request: ChatRequest,
    ) -> base::BoxFuture<'a, Result<ChatResponse, agent::Error>> {
        Box::pin(async move { self.complete_inner(request).await })
    }
}

impl OpenAiProvider {
    async fn complete_inner(&self, request: ChatRequest) -> Result<ChatResponse, agent::Error> {
        let url = format!(
            "{}/v1/chat/completions",
            self.config.base_url().trim_end_matches('/')
        );
        let body = RequestBody {
            model: self.config.model(),
            messages: [Message {
                role: "user",
                content: request.content(),
            }],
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
            agent::Error::new_with_source(
                agent::ErrorKind::RequestFailed,
                "failed to read provider response",
                Some(error),
            )
        })?;
        if !status.is_success() {
            return Err(status_error(status));
        }
        let decoded: ResponseBody = json_base::serde_json::from_slice(&bytes).map_err(|error| {
            agent::Error::new_with_source(
                agent::ErrorKind::InvalidResponse,
                "provider response is malformed",
                Some(error.into()),
            )
        })?;
        if decoded.choices.len() != 1 {
            return Err(agent::Error::new(
                agent::ErrorKind::InvalidResponse,
                "provider response is ambiguous",
            ));
        }
        let content = decoded
            .choices
            .into_iter()
            .next()
            .and_then(|choice| choice.message.content)
            .ok_or_else(|| {
                agent::Error::new(
                    agent::ErrorKind::InvalidResponse,
                    "provider response has no text",
                )
            })?;
        agent::ChatResponse::try_new(content)
    }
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

fn map_request_error(error: reqwest::Error) -> agent::Error {
    let kind = if error.is_timeout() {
        agent::ErrorKind::Timeout
    } else {
        agent::ErrorKind::RequestFailed
    };
    agent::Error::new_with_source(kind, "provider request failed", Some(error.into()))
}

fn status_error(status: StatusCode) -> agent::Error {
    let kind = match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => agent::ErrorKind::Authentication,
        StatusCode::TOO_MANY_REQUESTS => agent::ErrorKind::RateLimited,
        StatusCode::REQUEST_TIMEOUT => agent::ErrorKind::Timeout,
        status if status.is_server_error() => agent::ErrorKind::Unavailable,
        _ => agent::ErrorKind::RequestFailed,
    };
    let message = match kind {
        agent::ErrorKind::Authentication => "provider authentication failed",
        agent::ErrorKind::RateLimited => "provider rate limit exceeded",
        agent::ErrorKind::Timeout => "provider request timed out",
        agent::ErrorKind::Unavailable => "provider is unavailable",
        _ => "provider request failed",
    };
    agent::Error::new(kind, message)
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
    messages: [Message<'a>; 1],
}

#[derive(serde::Serialize)]
struct Message<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(serde::Deserialize)]
struct ResponseBody {
    choices: Vec<Choice>,
}

#[derive(serde::Deserialize)]
struct Choice {
    message: ResponseMessage,
}

#[derive(serde::Deserialize)]
struct ResponseMessage {
    content: Option<String>,
}
