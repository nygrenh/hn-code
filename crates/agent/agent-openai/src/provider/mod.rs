use crate::prelude::*;

use crate::{
    assemble::EventAssembler,
    status::{http_error, status_error},
    wire::RequestBody,
};
use agent::ModelCallRef;
use agent_http_base::{
    SseDecoder, read_bounded_body,
    reqwest::{self, Client, RequestBuilder, Response, header, redirect},
    retry_after,
};
use base::{BoxFuture, BoxStream};
use futures_util::{Stream, StreamExt, stream};
use observe_base::tracing::debug;
use runtime_base::CancellationToken;
use std::{collections::VecDeque, fmt, future::Future, pin::Pin, sync::Arc};

use local_models::LocalModelsEndpoint;
mod local_models;

/// Fuzz-only entry point for the private local model list parser.
#[cfg(feature = "fuzzing")]
pub(crate) fn fuzz_parse_local_models(body: &[u8]) {
    local_models::fuzz_parse_models(body);
}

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
    local_models: Option<LocalModelsEndpoint>,
}

impl OpenAiProvider {
    /// Builds a provider from validated settings.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ClientBuild`] if the HTTP client cannot be
    /// constructed. A literal loopback endpoint disables proxy use for that
    /// client. No request is made and no background work is started.
    ///
    /// # Example
    ///
    /// ```
    /// use hn_code_agent_openai::{OpenAiConfig, OpenAiProvider};
    ///
    /// # fn main() -> Result<(), hn_code_agent_openai::Error> {
    /// let config = OpenAiConfig::try_new("sk-test-key", "gpt-4o-mini")?;
    /// let provider = OpenAiProvider::new(config)?;
    /// assert_eq!(provider.config().model(), "gpt-4o-mini");
    /// # Ok(())
    /// # }
    /// ```
    pub fn new(config: OpenAiConfig) -> Result<Self, Error> {
        let local_models = LocalModelsEndpoint::parse(config.base_url());
        let client = http_client(local_models.is_some())?;
        Ok(Self {
            config,
            client,
            local_models,
        })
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

/// Reads the model list at an unsaved local OpenAI-compatible endpoint.
///
/// Only IP-literal loopback HTTP(S) addresses with the root or standard API
/// base path are accepted. A key, if given, is sent only to that endpoint.
/// The request is bounded, bypasses proxy settings and never follows redirects.
///
/// # Errors
/// Returns a semantic provider error on authentication, I/O or invalid response.
/// An unsupported address returns `Ok(None)` without I/O.
///
/// # Deadlines and cancellation
/// The caller owns the deadline. The token cancels the request and dropping the
/// future closes it. No task is spawned and no state is written.
///
/// # Panics
/// Does not panic.
pub async fn probe_local_models(
    base_url: &str,
    api_key: Option<&str>,
    cancel: CancellationToken,
) -> Result<Option<Vec<agent::LocalModel>>, agent::Error> {
    let Some(endpoint) = LocalModelsEndpoint::for_probe(base_url) else {
        return Ok(None);
    };
    if let Some(key) = api_key {
        crate::config::validate_api_key(key).map_err(|error| {
            translate_error(agent_openai_err!(
                Authentication,
                "api key is invalid",
                error
            ))
        })?;
    }
    let client = http_client(true).map_err(translate_error)?;
    local_models::fetch(&endpoint, &client, api_key, cancel)
        .await
        .map(Some)
        .map_err(translate_error)
}

fn http_client(loopback: bool) -> Result<Client, Error> {
    let builder = Client::builder().redirect(redirect::Policy::none());
    let builder = if loopback {
        builder.no_proxy()
    } else {
        builder
    };
    builder
        .build()
        .map_err(|error| agent_openai_err!(ClientBuild, "failed to build HTTP client", error))
}

fn with_key(request: RequestBuilder, api_key: Option<&str>) -> RequestBuilder {
    match api_key {
        Some(key) => request.bearer_auth(key),
        None => request,
    }
}

impl ModelProvider for OpenAiProvider {
    fn local_models<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<Option<Vec<agent::LocalModel>>, agent::Error>> {
        let Some(endpoint) = &self.local_models else {
            return Box::pin(async { Ok(None) });
        };
        Box::pin(async move {
            local_models::fetch(endpoint, &self.client, self.config.api_key(), cancel)
                .await
                .map(Some)
                .map_err(translate_error)
        })
    }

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
            replay_format: None,
        }
    }
}

type ByteStream = Pin<Box<dyn Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send>>;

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
        if let Some(data) = self.decoder.next_event().map_err(http_error)? {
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
                self.decoder.push(&chunk).map_err(http_error)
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
    let request = provider
        .client
        .post(config.chat_completions_url())
        .header(header::ACCEPT, "text/event-stream")
        .json(&body);
    let send = with_key(request, config.api_key()).send();
    let response = until_cancelled(cancel, Box::pin(send))
        .await?
        .map_err(request_error)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry_after = retry_after(response.headers());
    // Classification only: an unreadable or oversized body still classifies by status.
    let error_body = until_cancelled(cancel, read_bounded_body(response, MAX_ERROR_BODY_BYTES))
        .await?
        .unwrap_or_default();
    Err(status_error(status, retry_after, &error_body))
}

// Races `future` against the token; on cancellation the future is dropped.
async fn until_cancelled<F: Future>(
    cancel: &CancellationToken,
    future: F,
) -> Result<F::Output, Error> {
    agent_http_base::until_cancelled(cancel, future)
        .await
        .map_err(http_error)
}

fn cancelled_error() -> Error {
    agent_openai_err!(Cancelled, "provider stream was cancelled")
}

fn request_error(error: reqwest::Error) -> Error {
    http_error(agent_http_base::Error::from(error))
}

fn translate_error(error: Error) -> agent::Error {
    let kind = match error.kind() {
        ErrorKind::InvalidRequest => agent::ErrorKind::InvalidRequest,
        ErrorKind::ModelUnavailable => agent::ErrorKind::ModelUnavailable,
        ErrorKind::ContextTooLarge => agent::ErrorKind::ContextTooLarge,
        ErrorKind::InvalidResponse => agent::ErrorKind::InvalidResponse,
        ErrorKind::Timeout => agent::ErrorKind::Timeout,
        ErrorKind::Transport => agent::ErrorKind::Transport,
        ErrorKind::Authentication => agent::ErrorKind::Authentication,
        ErrorKind::Billing => agent::ErrorKind::Billing,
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
