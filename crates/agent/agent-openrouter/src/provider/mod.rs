//! The streaming chat-completions provider.
use crate::prelude::*;

use crate::{
    assemble::EventAssembler, errors::to_agent_error, status::status_error,
    wire::request::RequestBody,
};
use agent::{ModelCallRef, ReplayFormat};
use agent_http_base::{
    SseDecoder, read_bounded_body,
    reqwest::{Client, Response, header, redirect, retry},
    retry_after, until_cancelled,
};
use base::BoxStream;
use futures_util::{Stream, StreamExt, stream};
use observe_base::tracing::debug;
use runtime_base::CancellationToken;
use std::{collections::VecDeque, fmt, pin::Pin, sync::Arc};

pub(crate) const TITLE_HEADER: &str = "x-openrouter-title";
pub(crate) const TITLE: &str = "hn-code";
const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;
// Equals the largest blob a reply could become.
const MAX_REPLY_BYTES: usize = 64 * 1024 * 1024;
// Hundreds of bytes may carry one token, and the largest script takes many tokens.
const MAX_STREAM_BYTES: usize = 512 * 1024 * 1024;

/// A streaming OpenRouter chat-completions provider.
///
/// Holds one HTTP client and may serve concurrent streams. See
/// [`ModelProvider::stream`] for the event contract. Reasoning text becomes
/// thinking blocks; the merged `reasoning_details` array becomes one
/// [`ModelEvent::ReplayState`] and is sent back with that round's assistant
/// message. A state over [`agent::MAX_REPLAY_STATE_BYTES`] is dropped with a
/// warning and the round continues.
///
/// # Deadlines
///
/// The adapter sets no HTTP timeout, because a long reply is legitimate. The
/// caller bounds each poll and the whole round, then drops the stream.
/// Keep-alive comments produce no event, so they do not satisfy an idle deadline.
///
/// # Cancellation
///
/// Dropping the stream closes the connection; no task outlives it. A fired
/// token does the same and yields [`agent::ErrorKind::Cancelled`] first.
/// OpenRouter may have accepted, and billed, the request either way.
///
/// # Errors
///
/// Each failure is one last stream item, classified by HTTP status or by the
/// in-stream error object. Requests are never retried and redirects are not
/// followed. Provider error text is never kept and the key is never logged.
pub struct OpenRouterProvider {
    config: OpenRouterConfig,
    client: Client,
}

impl OpenRouterProvider {
    /// Builds a provider from validated settings.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ClientBuild`] if the local HTTP client cannot be
    /// constructed. No request is made and no background work is started.
    pub fn new(config: OpenRouterConfig) -> Result<Self, Error> {
        Ok(Self {
            config,
            client: build_client()?,
        })
    }

    /// Returns the provider settings without exposing the API key.
    pub const fn config(&self) -> &OpenRouterConfig {
        &self.config
    }
}

impl fmt::Debug for OpenRouterProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenRouterProvider")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Builds a client that never follows redirects or repeats a request.
pub(crate) fn build_client() -> Result<Client, Error> {
    Client::builder()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .build()
        .map_err(|error| agent_openrouter_err!(ClientBuild, "failed to build HTTP client", error))
}

/// Constructs an [`Arc`] suitable for injection as a model provider.
///
/// # Errors
///
/// Returns [`ErrorKind::ClientBuild`] if the local HTTP client cannot be
/// constructed. No request is made and no background work is started.
pub fn model_provider(config: OpenRouterConfig) -> Result<Arc<dyn ModelProvider>, Error> {
    Ok(Arc::new(OpenRouterProvider::new(config)?))
}

impl ModelProvider for OpenRouterProvider {
    fn stream<'a>(
        &'a self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> BoxStream<'a, Result<ModelEvent, agent::Error>> {
        let round = Round::new(self, request, cancel);
        Box::pin(stream::unfold(round, |mut round| async move {
            let item = round.next_item().await?;
            Some((item.map_err(to_agent_error), round))
        }))
    }

    fn capabilities(&self) -> ProviderCaps {
        ProviderCaps {
            tool_calls: true,
            thinking: true,
            reasoning_replay: ReasoningReplay::NotRequired,
            replay_format: Some(ReplayFormat::OpenRouterReasoningDetailsV1),
        }
    }
}

type ByteStream =
    Pin<Box<dyn Stream<Item = Result<bytes::Bytes, agent_http_base::reqwest::Error>> + Send>>;

/// State of one streamed model round.
struct Round<'a> {
    provider: &'a OpenRouterProvider,
    call: ModelCallRef,
    request: Option<ChatRequest>,
    cancel: CancellationToken,
    body: Option<ByteStream>,
    decoder: SseDecoder,
    assembler: EventAssembler,
    pending: VecDeque<ModelEvent>,
    failure: Option<Error>,
    received_bytes: usize,
    reply_bytes: usize,
    done: bool,
}

impl<'a> Round<'a> {
    fn new(
        provider: &'a OpenRouterProvider,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            provider,
            call: request.call(),
            request: Some(request),
            cancel,
            body: None,
            decoder: SseDecoder::new(),
            assembler: EventAssembler::default(),
            pending: VecDeque::new(),
            failure: None,
            received_bytes: 0,
            reply_bytes: 0,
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
                self.reply_bytes = self.reply_bytes.saturating_add(event.text_bytes());
                if self.reply_bytes > MAX_REPLY_BYTES {
                    self.pending.clear();
                    self.failure =
                        Some(agent_openrouter_err!(InvalidResponse, "reply is too large"));
                    continue;
                }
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
            return Err(agent_openrouter_err!(
                Internal,
                "provider stream has no body"
            ));
        };
        match until_cancelled(&self.cancel, body.next()).await? {
            Some(Ok(chunk)) => {
                self.received_bytes = self.received_bytes.saturating_add(chunk.len());
                if self.received_bytes > MAX_STREAM_BYTES {
                    return Err(agent_openrouter_err!(
                        InvalidResponse,
                        "provider stream is too large"
                    ));
                }
                Ok(self.decoder.push(&chunk)?)
            }
            Some(Err(error)) => Err(agent_http_base::Error::from(error).into()),
            None => self.assembler.on_eof(&mut self.pending),
        }
    }
}

async fn connect(
    provider: &OpenRouterProvider,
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
        .header(TITLE_HEADER, TITLE)
        .json(&body)
        .send();
    let response = until_cancelled(cancel, send)
        .await?
        .map_err(agent_http_base::Error::from)?;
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

fn cancelled_error() -> Error {
    agent_openrouter_err!(Cancelled, "provider stream was cancelled")
}
