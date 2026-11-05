use crate::prelude::*;

use futures_util::StreamExt;
use reqwest::{Client, StatusCode, header};
use std::{
    collections::VecDeque, error::Error as StdError, fmt, future::Future, sync::Arc, time::Duration,
};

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
    ///
    /// # Example
    ///
    /// ```
    /// use std::time::Duration;
    /// use tau_agent_openai::{OpenAiConfig, OpenAiProvider};
    ///
    /// # fn main() -> Result<(), tau_agent_openai::Error> {
    /// let config = OpenAiConfig::try_new("sk-test-key", "gpt-4o-mini", Duration::from_secs(30))?;
    /// let provider = OpenAiProvider::new(config)?;
    /// assert_eq!(provider.config().model(), "gpt-4o-mini");
    /// # Ok(())
    /// # }
    /// ```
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
    ) -> base::BoxFuture<'a, Result<ChatOutcome, agent::Error>> {
        Box::pin(async move { self.complete_inner(request).await.map_err(translate_error) })
    }

    fn stream<'a>(
        &'a self,
        request: ChatRequest,
    ) -> base::BoxFuture<
        'a,
        Result<base::BoxStream<'a, Result<ChatDelta, agent::Error>>, agent::Error>,
    > {
        Box::pin(async move {
            let stream = self.stream_inner(request).await.map_err(translate_error)?;
            let stream = stream.map(|item| item.map_err(translate_error));
            Ok(Box::pin(stream) as base::BoxStream<'a, Result<ChatDelta, agent::Error>>)
        })
    }
}

impl OpenAiProvider {
    /// Retries `attempt` a bounded number of times with fixed backoff,
    /// stopping at the first success, the first non-retryable error, or once
    /// [`MAX_ATTEMPTS`] have been made.
    async fn retry_with_backoff<T, F, Fut>(&self, mut attempt: F) -> Result<T, Error>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<T, Error>>,
    {
        let mut attempt_count = 1;
        loop {
            match attempt().await {
                Ok(value) => return Ok(value),
                Err(error) if attempt_count < MAX_ATTEMPTS && is_retryable(error.kind()) => {
                    if let Some(backoff) = RETRY_BACKOFF.get((attempt_count - 1) as usize) {
                        tokio::time::sleep(*backoff).await;
                    }
                    attempt_count += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    async fn complete_inner(&self, request: ChatRequest) -> Result<ChatOutcome, Error> {
        self.retry_with_backoff(|| self.attempt_once(&request))
            .await
    }

    async fn attempt_once(&self, request: &ChatRequest) -> Result<ChatOutcome, Error> {
        request
            .validate_provider_context(self.config.system_prompt().map_or(0, str::len))
            .map_err(|error| {
                agent_openai_err!(InvalidConfig, "provider context exceeds its budget", error)
            })?;
        let url = self.config.chat_completions_url();
        let body = RequestBody::new(
            &self.config,
            build_messages(&self.config, request),
            build_tools(request.tools())?,
            false,
        );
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
        parse_response_body(&bytes)
    }
}

/// Parses one chat-completions response body into a provider-neutral
/// [`ChatOutcome`]. Shared by the live request path and tests so the mapping
/// from wire types to `agent` types is exercised identically in both.
pub(crate) fn parse_response_body(bytes: &[u8]) -> Result<ChatOutcome, Error> {
    let decoded: ResponseBody = json_base::serde_json::from_slice(bytes).map_err(|error| {
        agent_openai_err!(InvalidResponse, "provider response is malformed", error)
    })?;
    let mut choices = decoded.choices;
    if choices.len() != 1 {
        return Err(agent_openai_err!(
            InvalidResponse,
            "provider response is ambiguous",
        ));
    }
    let message = choices
        .pop()
        .ok_or_else(|| agent_openai_err!(InvalidResponse, "provider response is ambiguous",))?
        .message;
    if let Some(tool_calls) = message.tool_calls.filter(|calls| !calls.is_empty()) {
        let tool_calls = tool_calls
            .into_iter()
            .map(|call| {
                agent::ToolCall::try_new(call.id, call.function.name, call.function.arguments)
                    .map_err(|error| {
                        agent_openai_err!(InvalidResponse, "provider tool call is invalid", error)
                    })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        return agent::ChatOutcome::try_tool_calls(tool_calls).map_err(|error| {
            agent_openai_err!(InvalidResponse, "provider tool calls are invalid", error)
        });
    }
    let content = message
        .content
        .ok_or_else(|| agent_openai_err!(InvalidResponse, "provider response has no text",))?;
    let response = agent::ChatResponse::try_new(content).map_err(|error| {
        agent_openai_err!(InvalidResponse, "provider response text is invalid", error)
    })?;
    let response = match decoded.usage {
        Some(usage) => response.with_usage(agent::ChatUsage {
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            total_tokens: usage.total_tokens,
        }),
        None => response,
    };
    Ok(ChatOutcome::Message(response))
}

impl OpenAiProvider {
    /// Retries connecting and receiving the first SSE delta. Once a delta has
    /// been yielded from the returned stream, any further failure is
    /// terminal: a client that already rendered partial tokens cannot safely
    /// have the request silently restarted underneath it.
    async fn stream_inner(
        &self,
        request: ChatRequest,
    ) -> Result<base::BoxStream<'_, Result<ChatDelta, Error>>, Error> {
        match self
            .retry_with_backoff(|| self.attempt_stream_once(&request))
            .await?
        {
            FirstOutcome::Delta(first, state) => {
                let stream = futures_util::stream::unfold(
                    (Some(Ok(first)), state),
                    |(queued, mut state)| async move {
                        if let Some(item) = queued {
                            return Some((item, (None, state)));
                        }
                        let item = pull_next(&mut state).await?;
                        Some((item, (None, state)))
                    },
                );
                Ok(Box::pin(stream))
            }
            FirstOutcome::Empty => Ok(Box::pin(futures_util::stream::empty())),
        }
    }

    async fn attempt_stream_once(&self, request: &ChatRequest) -> Result<FirstOutcome, Error> {
        request
            .validate_provider_context(self.config.system_prompt().map_or(0, str::len))
            .map_err(|error| {
                agent_openai_err!(InvalidConfig, "provider context exceeds its budget", error)
            })?;
        let url = self.config.chat_completions_url();
        let body = RequestBody::new(
            &self.config,
            build_messages(&self.config, request),
            build_tools(request.tools())?,
            true,
        );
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
        if !status.is_success() {
            return Err(status_error(status));
        }
        let mut state = StreamState {
            body: Box::pin(response.bytes_stream()),
            buffer: Vec::new(),
            pending: VecDeque::new(),
            total_bytes: 0,
            done: false,
        };
        match pull_next(&mut state).await {
            Some(Ok(delta)) => Ok(FirstOutcome::Delta(delta, state)),
            Some(Err(error)) => Err(error),
            None => Ok(FirstOutcome::Empty),
        }
    }
}

pub(crate) fn build_messages<'a>(
    config: &'a OpenAiConfig,
    request: &'a ChatRequest,
) -> Vec<Message<'a>> {
    let mut messages: Vec<Message<'a>> = config
        .system_prompt()
        .map(|system_prompt| text_message(WireRole::System, system_prompt))
        .into_iter()
        .chain(
            request
                .workspace_context()
                .map(|context| text_message(WireRole::System, context)),
        )
        .chain(
            request
                .history()
                .iter()
                .map(|turn| text_message(wire_role(turn.role()), turn.content())),
        )
        .chain(std::iter::once(text_message(
            WireRole::User,
            request.content(),
        )))
        .collect();
    for activity in request.tool_activity() {
        messages.push(Message {
            role: WireRole::Assistant,
            content: None,
            tool_calls: activity
                .calls()
                .iter()
                .map(|call| WireToolCallOut {
                    id: call.id().as_str(),
                    kind: "function",
                    function: WireFunctionCall {
                        name: call.name(),
                        arguments: call.arguments(),
                    },
                })
                .collect(),
            tool_call_id: None,
        });
        for call in activity.calls() {
            let Some(result) = activity
                .results()
                .iter()
                .find(|result| result.call_id() == call.id())
            else {
                continue;
            };
            messages.push(Message {
                role: WireRole::Tool,
                content: Some(result.content()),
                tool_calls: Vec::new(),
                tool_call_id: Some(call.id().as_str()),
            });
        }
    }
    messages
}

fn text_message(role: WireRole, content: &str) -> Message<'_> {
    Message {
        role,
        content: Some(content),
        tool_calls: Vec::new(),
        tool_call_id: None,
    }
}

pub(crate) fn build_tools(
    tools: &[agent::ToolDefinition],
) -> Result<Vec<WireToolDefinition<'_>>, Error> {
    tools
        .iter()
        .map(|tool| {
            let parameters = json_base::serde_json::value::RawValue::from_string(
                tool.parameters_schema().to_owned(),
            )
            .map_err(|error| {
                agent_openai_err!(
                    InvalidConfig,
                    "tool parameters schema is not valid json",
                    error
                )
            })?;
            Ok(WireToolDefinition {
                kind: "function",
                function: WireFunctionDefinition {
                    name: tool.name(),
                    description: tool.description(),
                    parameters,
                },
            })
        })
        .collect()
}

/// Outcome of connecting and reading up to the first streamed delta.
enum FirstOutcome {
    Delta(ChatDelta, StreamState),
    /// The provider closed the stream (a clean `[DONE]`) before any delta.
    Empty,
}

type ByteStream =
    std::pin::Pin<Box<dyn futures_util::Stream<Item = reqwest::Result<bytes::Bytes>> + Send>>;

/// In-progress SSE stream state: raw bytes not yet split into events, and
/// events already parsed into deltas waiting to be yielded.
struct StreamState {
    body: ByteStream,
    buffer: Vec<u8>,
    pending: VecDeque<ChatDelta>,
    total_bytes: usize,
    done: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) enum EventOutcome {
    Delta(String, Option<ChatUsage>),
    Done,
    Empty,
}

/// Pulls the next delta out of `state`, reading more of the response body as
/// needed. Returns `None` once the stream is exhausted or has terminally
/// errored.
async fn pull_next(state: &mut StreamState) -> Option<Result<ChatDelta, Error>> {
    loop {
        if let Some(delta) = state.pending.pop_front() {
            return Some(Ok(delta));
        }
        if state.done {
            return None;
        }
        if let Some(event_bytes) = extract_event(&mut state.buffer) {
            match parse_event(&event_bytes) {
                Ok(EventOutcome::Delta(text, usage)) => {
                    state.pending.push_back(ChatDelta { text, usage });
                    continue;
                }
                Ok(EventOutcome::Done) => {
                    state.done = true;
                    continue;
                }
                Ok(EventOutcome::Empty) => continue,
                Err(error) => {
                    state.done = true;
                    return Some(Err(error));
                }
            }
        }
        match state.body.next().await {
            Some(Ok(chunk)) => {
                state.total_bytes = state.total_bytes.saturating_add(chunk.len());
                if state.total_bytes > MAX_RESPONSE_BYTES {
                    state.done = true;
                    return Some(Err(agent_openai_err!(
                        RequestFailed,
                        "failed to read provider response",
                        ResponseTooLarge,
                    )));
                }
                state.buffer.extend_from_slice(&chunk);
            }
            Some(Err(error)) => {
                state.done = true;
                return Some(Err(agent_openai_err!(
                    RequestFailed,
                    "failed to read provider response",
                    error,
                )));
            }
            None => {
                state.done = true;
                return None;
            }
        }
    }
}

/// Extracts one complete SSE event (without its trailing blank-line
/// separator) from the front of `buffer`, if one is fully buffered.
fn extract_event(buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let (event_len, separator_len) = find_boundary(buffer)?;
    let event = buffer.get(..event_len)?.to_vec();
    buffer.drain(..event_len + separator_len);
    Some(event)
}

fn find_boundary(buffer: &[u8]) -> Option<(usize, usize)> {
    for index in 0..buffer.len() {
        let rest = buffer.get(index..)?;
        if rest.starts_with(b"\r\n\r\n") {
            return Some((index, 4));
        }
        if rest.starts_with(b"\n\n") {
            return Some((index, 2));
        }
    }
    None
}

/// Parses one SSE event's `data:` line(s) into a delta, `[DONE]`, or empty.
pub(crate) fn parse_event(event_bytes: &[u8]) -> Result<EventOutcome, Error> {
    let text = String::from_utf8_lossy(event_bytes);
    let mut outcome = EventOutcome::Empty;
    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.strip_prefix(' ').unwrap_or(data);
        if data == "[DONE]" {
            return Ok(EventOutcome::Done);
        }
        let chunk: StreamChunk = json_base::serde_json::from_str(data).map_err(|error| {
            agent_openai_err!(InvalidResponse, "provider stream event is malformed", error)
        })?;
        let usage = chunk.usage.map(|usage| ChatUsage {
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            total_tokens: usage.total_tokens,
        });
        let content = chunk
            .choices
            .into_iter()
            .next()
            .and_then(|choice| choice.delta.content)
            .filter(|content| !content.is_empty());
        if content.is_some() || usage.is_some() {
            outcome = EventOutcome::Delta(content.unwrap_or_default(), usage);
        }
    }
    Ok(outcome)
}

/// Fuzz-only access to private SSE/response parsing, gated behind the
/// `fuzzing` feature so it never ships in the production API.
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzz_support {
    use super::{ResponseBody, extract_event, parse_event};

    /// Mirrors the streaming loop's per-chunk framing and event parse.
    pub fn parse_sse_bytes(bytes: &[u8]) {
        let mut buffer = bytes.to_vec();
        while let Some(event) = extract_event(&mut buffer) {
            let _result = parse_event(&event);
        }
    }

    /// Mirrors `attempt_once`'s non-streaming response decode.
    pub fn parse_response_bytes(bytes: &[u8]) {
        let _result: Result<ResponseBody, _> = json_base::serde_json::from_slice(bytes);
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

const fn wire_role(role: ChatRole) -> WireRole {
    match role {
        ChatRole::User => WireRole::User,
        ChatRole::Assistant => WireRole::Assistant,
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

#[derive(Debug, serde::Serialize)]
pub(crate) struct RequestBody<'a> {
    model: &'a str,
    messages: Vec<Message<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireToolDefinition<'a>>,
}

impl<'a> RequestBody<'a> {
    pub(crate) fn new(
        config: &'a OpenAiConfig,
        messages: Vec<Message<'a>>,
        tools: Vec<WireToolDefinition<'a>>,
        streaming: bool,
    ) -> Self {
        Self {
            model: config.model(),
            messages,
            max_tokens: config.max_tokens(),
            temperature: config.temperature(),
            stream: streaming.then_some(true),
            stream_options: streaming.then_some(StreamOptions {
                include_usage: true,
            }),
            tools,
        }
    }
}

#[derive(Debug, serde::Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct Message<'a> {
    role: WireRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<WireToolCallOut<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<&'a str>,
}

/// Wire-protocol role string for a chat message.
#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum WireRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct WireToolDefinition<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunctionDefinition<'a>,
}

#[derive(Debug, serde::Serialize)]
struct WireFunctionDefinition<'a> {
    name: &'a str,
    description: &'a str,
    parameters: Box<json_base::serde_json::value::RawValue>,
}

#[derive(Debug, serde::Serialize)]
struct WireToolCallOut<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunctionCall<'a>,
}

#[derive(Debug, serde::Serialize)]
struct WireFunctionCall<'a> {
    name: &'a str,
    arguments: &'a str,
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct ResponseBody {
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Debug, serde::Deserialize)]
struct Usage {
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
}

#[derive(Debug, serde::Deserialize)]
struct Choice {
    message: ResponseMessage,
}

#[derive(Debug, serde::Deserialize)]
struct ResponseMessage {
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<WireToolCallIn>>,
}

#[derive(Debug, serde::Deserialize)]
struct WireToolCallIn {
    id: String,
    function: WireFunctionCallIn,
}

#[derive(Debug, serde::Deserialize)]
struct WireFunctionCallIn {
    name: String,
    #[serde(default)]
    arguments: String,
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct StreamChunk {
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Debug, serde::Deserialize)]
struct StreamChoice {
    delta: StreamDelta,
}

#[derive(Debug, serde::Deserialize)]
struct StreamDelta {
    #[serde(default)]
    content: Option<String>,
}
