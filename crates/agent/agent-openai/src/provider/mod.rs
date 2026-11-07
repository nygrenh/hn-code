use crate::prelude::*;

use crate::{
    assemble::EventAssembler,
    sse::SseDecoder,
    status::{parse_retry_after, status_error},
    wire::RequestBody,
};
use agent::ModelCallRef;
use base::BoxStream;
use futures_util::{
    Stream, StreamExt,
    future::{Either, select},
    stream,
};
use observe_base::tracing::debug;
use reqwest::{Client, Response, header, redirect};
use runtime_base::CancellationToken;
use std::{collections::VecDeque, fmt, future::Future, pin::Pin, pin::pin, sync::Arc};

const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;
// Equals the largest blob a reply could become.
const MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;

/// A streaming OpenAI-compatible chat-completions provider.
///
/// Holds one HTTP client and may serve concurrent streams. See
/// [`ModelProvider::stream`] for the event contract.
///
/// # Deadlines
///
/// The adapter sets no HTTP timeout, because a long reply is legitimate. The
/// caller enforces `provider_first_event` and `provider_idle` around each poll
/// and `provider_call_max` around the round, then drops the stream. Keep-alive
/// comments produce no event, so they do not satisfy `provider_idle`.
///
/// # Cancellation
///
/// Dropping the stream closes the connection, which aborts the HTTP request;
/// no task outlives it. A fired token does the same and yields
/// [`agent::ErrorKind::Cancelled`] first. The provider may have accepted the
/// request either way.
///
/// # Errors
///
/// Each failure is one last stream item classified by HTTP status and by the
/// error object in the body or stream. Requests are never retried and
/// redirects are not followed, so the key reaches only the configured endpoint.
/// Provider error text is never kept, and the key is never logged.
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
    /// constructed. No request is made and no background work is started.
    ///
    /// # Example
    ///
    /// ```
    /// use tau_agent_openai::{OpenAiConfig, OpenAiProvider};
    ///
    /// # fn main() -> Result<(), tau_agent_openai::Error> {
    /// let config = OpenAiConfig::try_new("sk-test-key", "gpt-4o-mini")?;
    /// let provider = OpenAiProvider::new(config)?;
    /// assert_eq!(provider.config().model(), "gpt-4o-mini");
    /// # Ok(())
    /// # }
    /// ```
    pub fn new(config: OpenAiConfig) -> Result<Self, Error> {
        let client = Client::builder()
            .redirect(redirect::Policy::none())
            .build()
            .map_err(|error| {
                agent_openai_err!(ClientBuild, "failed to build HTTP client", error)
            })?;
        Ok(Self { config, client })
    }

    /// Returns the provider settings without exposing the API key.
    pub const fn config(&self) -> &OpenAiConfig {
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
/// constructed. No request is made and no background work is started.
pub fn model_provider(config: OpenAiConfig) -> Result<Arc<dyn ModelProvider>, Error> {
    Ok(Arc::new(OpenAiProvider::new(config)?))
}

impl ModelProvider for OpenAiProvider {
    fn stream<'a>(
        &'a self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> BoxStream<'a, Result<ModelEvent, agent::Error>> {
        let round = Round::new(self, request, cancel);
        Box::pin(stream::unfold(round, |mut round| async move {
            let item = round.next_item().await?;
            Some((item.map_err(translate_error), round))
        }))
    }

    fn capabilities(&self) -> ProviderCaps {
        ProviderCaps {
            tool_calls: true,
            thinking: true,
            reasoning_replay: ReasoningReplay::NotRequired,
        }
    }
}

type ByteStream = Pin<Box<dyn Stream<Item = reqwest::Result<bytes::Bytes>> + Send>>;

/// State of one streamed model round.
struct Round<'a> {
    provider: &'a OpenAiProvider,
    call: ModelCallRef,
    request: Option<ChatRequest>,
    cancel: CancellationToken,
    body: Option<ByteStream>,
    decoder: SseDecoder,
    assembler: EventAssembler,
    pending: VecDeque<ModelEvent>,
    failure: Option<Error>,
    received_bytes: usize,
    done: bool,
}

impl<'a> Round<'a> {
    fn new(provider: &'a OpenAiProvider, request: ChatRequest, cancel: CancellationToken) -> Self {
        Self {
            provider,
            call: request.call(),
            request: Some(request),
            cancel,
            body: None,
            decoder: SseDecoder::default(),
            assembler: EventAssembler::default(),
            pending: VecDeque::new(),
            failure: None,
            received_bytes: 0,
            done: false,
        }
    }

    async fn next_item(&mut self) -> Option<Result<ModelEvent, Error>> {
        loop {
            if self.done {
                return None;
            }
            if self.cancel.is_cancelled() {
                self.failure = Some(cancelled_error());
                self.pending.clear();
            }
            if let Some(event) = self.pending.pop_front() {
                return Some(Ok(event));
            }
            if let Some(error) = self.failure.take() {
                self.done = true;
                self.body = None;
                debug!(
                    turn_id = %self.call.turn_id(),
                    round = self.call.round(),
                    kind = ?error.kind(),
                    "provider stream failed"
                );
                return Some(Err(error));
            }
            if self.assembler.ended() {
                self.done = true;
                self.body = None;
                debug!(
                    turn_id = %self.call.turn_id(),
                    round = self.call.round(),
                    received_bytes = self.received_bytes,
                    "provider stream finished"
                );
                return None;
            }
            if let Err(error) = self.advance().await {
                self.failure = Some(error);
            }
        }
    }

    async fn advance(&mut self) -> Result<(), Error> {
        if let Some(request) = self.request.take() {
            let response = connect(self.provider, &request, &self.cancel).await?;
            self.body = Some(Box::pin(response.bytes_stream()));
            return Ok(());
        }
        if let Some(data) = self.decoder.next_event()? {
            return self.assembler.on_data(&data, &mut self.pending);
        }
        let Some(body) = self.body.as_mut() else {
            return Err(agent_openai_err!(Internal, "provider stream has no body"));
        };
        match until_cancelled(&self.cancel, body.next()).await? {
            Some(Ok(chunk)) => {
                self.received_bytes = self.received_bytes.saturating_add(chunk.len());
                if self.received_bytes > MAX_STREAM_BYTES {
                    return Err(agent_openai_err!(
                        InvalidResponse,
                        "provider stream is too large"
                    ));
                }
                self.decoder.push(&chunk)
            }
            Some(Err(error)) => Err(request_error(error)),
            None => self.assembler.on_eof(&mut self.pending),
        }
    }
}

async fn connect(
    provider: &OpenAiProvider,
    request: &ChatRequest,
    cancel: &CancellationToken,
) -> Result<Response, Error> {
    let config = &provider.config;
    let body = RequestBody::try_new(config, request)?;
    let call = request.call();
    debug!(
        turn_id = %call.turn_id(),
        round = call.round(),
        model = config.model(),
        input_bytes = request.input_bytes(),
        "provider stream starting"
    );
    let send = provider
        .client
        .post(config.chat_completions_url())
        .bearer_auth(config.api_key())
        .header(header::ACCEPT, "text/event-stream")
        .json(&body)
        .send();
    let response = until_cancelled(cancel, Box::pin(send))
        .await?
        .map_err(request_error)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_retry_after);
    let error_body = until_cancelled(cancel, read_error_body(response)).await?;
    Err(status_error(status, retry_after, &error_body))
}

// Races `future` against the token; on cancellation the future is dropped.
async fn until_cancelled<F: Future>(
    cancel: &CancellationToken,
    future: F,
) -> Result<F::Output, Error> {
    let future = pin!(future);
    let cancelled = pin!(cancel.cancelled());
    match select(future, cancelled).await {
        Either::Left((output, _)) => Ok(output),
        Either::Right(((), _)) => Err(cancelled_error()),
    }
}

// Classification only: a body that fails midway still classifies by status.
async fn read_error_body(response: Response) -> Vec<u8> {
    let mut body = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(Ok(chunk)) = chunks.next().await {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_ERROR_BODY_BYTES {
            break;
        }
    }
    body
}

fn cancelled_error() -> Error {
    agent_openai_err!(Cancelled, "provider stream was cancelled")
}

fn request_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        agent_openai_err!(Timeout, "provider request timed out", error)
    } else if error.is_builder() {
        agent_openai_err!(Internal, "provider request could not be built", error)
    } else {
        agent_openai_err!(Transport, "provider connection failed", error)
    }
}

fn translate_error(error: Error) -> agent::Error {
    let kind = match error.kind() {
        ErrorKind::InvalidRequest => agent::ErrorKind::InvalidRequest,
        ErrorKind::ContextTooLarge => agent::ErrorKind::ContextTooLarge,
        ErrorKind::InvalidResponse => agent::ErrorKind::InvalidResponse,
        ErrorKind::Timeout => agent::ErrorKind::Timeout,
        ErrorKind::Transport => agent::ErrorKind::Transport,
        ErrorKind::Authentication => agent::ErrorKind::Authentication,
        ErrorKind::RateLimited { retry_after } => agent::ErrorKind::RateLimited { retry_after },
        ErrorKind::Unavailable => agent::ErrorKind::Unavailable,
        ErrorKind::Cancelled => agent::ErrorKind::Cancelled,
        ErrorKind::InvalidConfig | ErrorKind::ClientBuild | ErrorKind::Internal => {
            agent::ErrorKind::Internal
        }
    };
    let message = error.message().to_owned();
    error_base::translate(error, kind, message)
}
