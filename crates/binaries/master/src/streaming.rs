#![allow(
    unused_imports,
    reason = "MasterEndpoint comes from crate::connection::*, and Error/ErrorKind from a direct crate import"
)]
use crate::prelude::*;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use agent::{ChatRequest, ChatRole, ChatTurn, ModelProvider};
use blobs::{Blob, BlobStore};
use blobs_fs::FileBlobStore;
use exec::{Cancellation, CommandExecutor, CommandRequest, CommandResult, CommandStatus};
use exec_local::LocalExecutor;
use futures_util::StreamExt;
use id_base::{RequestId, SessionId};
use observe_base::tracing::{debug, info, warn};
use protocol::{Command, ExecutionResponse, Frame, Message};
use replica::to_wire_event;
use session::SessionRepository;
use time_base::Timestamp;
use worktree_git::GitWorktreeManager;

use crate::config::*;
use crate::connection::*;
use crate::wire::*;
use crate::{Error, ErrorKind};

pub(crate) mod workspace;

enum AssistantStreamTarget<'a> {
    Connection(ConnectionContext<'a>),
    Frames(tokio::sync::mpsc::Sender<Frame>),
}

pub(crate) struct ExecutionRuntime {
    pub(crate) executor: LocalExecutor,
    pub(crate) worktrees: GitWorktreeManager,
    pub(crate) blobs: FileBlobStore,
    pub(crate) repository: PathBuf,
    pub(crate) worktree_root: PathBuf,
    pub(crate) workspace: WorkspaceName,
    pub(crate) active_execution_cancellations: Mutex<HashMap<String, Cancellation>>,
    pub(crate) workspace_locks: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
    pub(crate) apply_lock: tokio::sync::Mutex<()>,
    pub(crate) task_owner: MasterTaskOwner,
}

impl std::fmt::Debug for ExecutionRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExecutionRuntime")
            .field("workspace", &self.workspace)
            .field("repository", &self.repository)
            .field("worktree_root", &self.worktree_root)
            .finish_non_exhaustive()
    }
}

/// Removes one active local execution cancellation token when its work exits.
///
/// The enclosing handler owns the token's cancellation decision. In particular,
/// normal completion must not cancel a later provider round.
pub(crate) struct ActiveExecutionCancellation {
    runtime: Arc<ExecutionRuntime>,
    key: String,
}

impl Drop for ActiveExecutionCancellation {
    fn drop(&mut self) {
        if let Ok(mut active) = self.runtime.active_execution_cancellations.lock() {
            let _cancellation = active.remove(&self.key);
        }
    }
}

impl ExecutionRuntime {
    pub(crate) fn install_execution_cancellation(
        self: &Arc<Self>,
        key: String,
        cancellation: Cancellation,
    ) -> Result<ActiveExecutionCancellation, Error> {
        let mut active = self
            .active_execution_cancellations
            .lock()
            .map_err(|_poisoned| {
                master_err!(Lifecycle, "active execution cancellation state is poisoned")
            })?;
        if active.contains_key(&key) {
            return Err(master_err!(
                Lifecycle,
                "local execution cancellation key is already active"
            ));
        }
        active.insert(key.clone(), cancellation);
        Ok(ActiveExecutionCancellation {
            runtime: Arc::clone(self),
            key,
        })
    }

    fn execution_cancellation(&self, key: &str) -> Result<Option<Cancellation>, Error> {
        Ok(self
            .active_execution_cancellations
            .lock()
            .map_err(|_poisoned| {
                master_err!(Lifecycle, "active execution cancellation state is poisoned")
            })?
            .get(key)
            .cloned())
    }

    pub(crate) fn cancel_session_execution(&self, session_id: id_base::Id) -> Result<bool, Error> {
        let active = self
            .active_execution_cancellations
            .lock()
            .map_err(|_poisoned| {
                master_err!(Lifecycle, "active execution cancellation state is poisoned")
            })?;
        let tool_prefix = format!("tool/{session_id}/");
        let execution_prefix = format!("execution/{session_id}/");
        let mut cancelled = false;
        for (key, cancellation) in active.iter() {
            if key.starts_with(&tool_prefix) || key.starts_with(&execution_prefix) {
                cancellation.cancel();
                cancelled = true;
            }
        }
        Ok(cancelled)
    }

    pub(crate) fn cancel_active_execution(&self) -> Result<bool, Error> {
        let active = self
            .active_execution_cancellations
            .lock()
            .map_err(|_poisoned| {
                master_err!(Lifecycle, "active execution cancellation state is poisoned")
            })?;
        for cancellation in active.values() {
            cancellation.cancel();
        }
        Ok(!active.is_empty())
    }
}
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct WorkspaceName(String);

impl WorkspaceName {
    pub(crate) fn try_new(value: String) -> Result<Self, Error> {
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(master_err!(Startup, "execution workspace name is invalid"));
        }
        Ok(Self(value))
    }
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}
impl<R> MasterEndpoint<R>
where
    R: SessionRepository + Send + Sync + 'static,
{
    /// Handles one `AppendMessage` command: commits the user event, then
    /// either replays an already-durable assistant response or generates a
    /// new one and persists it.
    ///
    /// `mode` selects how generation happens. [`AppendMessageMode::Streaming`]
    /// pushes [`Message::ChatResponseChunk`] frames on `connection` as the
    /// provider yields deltas, falling back to non-streaming completion when
    /// the provider has no streaming support (see
    /// [`Self::generate_assistant_response`]). [`AppendMessageMode::NonStreaming`]
    /// always calls the provider's non-streaming port directly: there is no
    /// connection available to push chunks over, so a streaming attempt
    /// would have nowhere to send its deltas.
    pub(crate) async fn handle_append_message(
        &self,
        request_id: id_base::Id,
        session_id: id_base::Id,
        content: String,
        mode: AppendMessageMode<'_>,
    ) -> Result<Frame, Error> {
        debug!(
            request_id = %request_id,
            session_id = %session_id,
            content_length = content.len(),
            "master received a chat message"
        );
        // Validate before committing anything durable: invalid input must
        // never produce a committed message event. Borrowed, since the
        // constructed request itself is discarded here.
        ChatRequest::try_new(
            RequestId::from_uuid(request_id),
            Vec::new(),
            content.as_str(),
        )
        .map_err(|error| master_err!(Model, "model request is invalid", error,))?;
        // Serialize chat retries within this endpoint. Durable storage
        // remains the cross-restart authority; this lock prevents live
        // duplicate callers from invoking the provider concurrently.
        let snapshot = self
            .service
            .session(SessionId::from_uuid(session_id))
            .await
            .map_err(|error| master_err!(Service, "master could not load the session", error,))?;
        let provider = {
            let profiles = self.model_profiles.read().map_err(|_lock_error| {
                master_err!(Lifecycle, "model profile registry lock is poisoned")
            })?;
            let profile = snapshot
                .model_profile()
                .unwrap_or(profiles.default_profile.as_str());
            profiles.provider(profile).cloned().ok_or_else(|| {
                master_err!(
                    Unavailable,
                    "no model profile is configured; use AddModelProfile or AddOpenRouterModelProfile first"
                )
            })?
        };
        let outcome = self
            .service
            .append_message_command(
                SessionId::from_uuid(session_id),
                RequestId::from_uuid(request_id),
                Command::AppendMessage {
                    request_id,
                    session_id,
                    content: content.clone(),
                }
                .identity(),
                Timestamp::now_utc(),
                content.clone(),
            )
            .await
            .map_err(|error| master_err!(Service, "master could not append a message", error,))?;
        let semantic_request_id = RequestId::from_uuid(request_id);
        let durable = self
            .service
            .assistant_response(SessionId::from_uuid(session_id), semantic_request_id)
            .await
            .map_err(|error| {
                master_err!(
                    Service,
                    "master could not recover an assistant response",
                    error,
                )
            })?;
        let response_event = if let Some(event) = durable {
            debug!(
                request_id = %semantic_request_id,
                session_id = %session_id,
                "master replaying a durable assistant response"
            );
            event
        } else {
            let message_sequence = outcome.event().sequence();
            let history_start = message_sequence
                .saturating_sub(HISTORY_WINDOW_EVENTS as u64)
                .max(1);
            let history = if history_start < message_sequence {
                let page = self
                    .service
                    .event_page(
                        SessionId::from_uuid(session_id),
                        history_start,
                        (message_sequence - history_start) as usize,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not load chat history", error,)
                    })?;
                page.events()
                    .iter()
                    .filter_map(|event| match event.payload() {
                        event_log::EventPayload::Message { content } => {
                            ChatTurn::try_new(ChatRole::User, content.clone()).ok()
                        }
                        event_log::EventPayload::AssistantResponse(response) => {
                            ChatTurn::try_new(ChatRole::Assistant, response.content()).ok()
                        }
                        _ => None,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let request = ChatRequest::try_new(semantic_request_id, history, content.clone())
                .map_err(|error| master_err!(Model, "model request is invalid", error,))?;
            let request = if self.execution.is_some() {
                request
                    .with_tools(vec![run_command_tool_definition()?])
                    .map_err(|error| master_err!(Model, "chat tools are invalid", error,))?
            } else {
                request
            };
            info!(
                request_id = %semantic_request_id,
                session_id = %session_id,
                timeout_ms = self.config.model_timeout().as_millis(),
                "master calling the model provider"
            );
            let call_started = std::time::Instant::now();
            let (content, usage) = match mode {
                AppendMessageMode::NonStreaming => {
                    let completion = self.complete_with_tools(
                        provider.as_ref(),
                        semantic_request_id,
                        session_id,
                        request,
                    );
                    tokio::pin!(completion);
                    match ::tokio::time::timeout(self.config.model_timeout(), &mut completion).await
                    {
                        Ok(result) => result?,
                        Err(error) => {
                            if self.cancel_active_tool(session_id)? {
                                let cleanup = ::tokio::time::timeout(
                                    TOOL_CANCELLATION_CLEANUP_TIMEOUT,
                                    &mut completion,
                                )
                                .await
                                .map_err(|cleanup_error| {
                                    master_err!(
                                        Lifecycle,
                                        "model tool cleanup timed out after cancellation",
                                        cleanup_error,
                                    )
                                })?;
                                if let Err(cleanup_error) = cleanup
                                    && cleanup_error.kind() == ErrorKind::Lifecycle
                                {
                                    return Err(cleanup_error);
                                }
                            }
                            warn!(
                                request_id = %semantic_request_id,
                                session_id = %session_id,
                                elapsed_ms = call_started.elapsed().as_millis(),
                                "model completion timed out"
                            );
                            return Err(master_err!(Model, "model completion timed out", error,));
                        }
                    }
                }
                AppendMessageMode::Streaming(ctx) => {
                    let generation = self.generate_assistant_response(
                        provider.as_ref(),
                        semantic_request_id,
                        request_id,
                        session_id,
                        request,
                        AssistantStreamTarget::Connection(ctx),
                    );
                    tokio::pin!(generation);
                    match ::tokio::time::timeout(self.config.model_timeout(), &mut generation).await
                    {
                        Ok(result) => result?,
                        Err(error) => {
                            if self.cancel_active_tool(session_id)? {
                                let cleanup = ::tokio::time::timeout(
                                    TOOL_CANCELLATION_CLEANUP_TIMEOUT,
                                    &mut generation,
                                )
                                .await
                                .map_err(|cleanup_error| {
                                    master_err!(
                                        Lifecycle,
                                        "model tool cleanup timed out after cancellation",
                                        cleanup_error,
                                    )
                                })?;
                                if let Err(cleanup_error) = cleanup
                                    && cleanup_error.kind() == ErrorKind::Lifecycle
                                {
                                    return Err(cleanup_error);
                                }
                            }
                            warn!(
                                request_id = %semantic_request_id,
                                session_id = %session_id,
                                elapsed_ms = call_started.elapsed().as_millis(),
                                "model completion timed out"
                            );
                            return Err(master_err!(Model, "model completion timed out", error,));
                        }
                    }
                }
                AppendMessageMode::StreamingFrames(sender) => {
                    let generation = self.generate_assistant_response(
                        provider.as_ref(),
                        semantic_request_id,
                        request_id,
                        session_id,
                        request,
                        AssistantStreamTarget::Frames(sender),
                    );
                    tokio::pin!(generation);
                    match ::tokio::time::timeout(self.config.model_timeout(), &mut generation).await
                    {
                        Ok(result) => result?,
                        Err(error) => {
                            if self.cancel_active_tool(session_id)? {
                                let cleanup = ::tokio::time::timeout(
                                    TOOL_CANCELLATION_CLEANUP_TIMEOUT,
                                    &mut generation,
                                )
                                .await
                                .map_err(|cleanup_error| {
                                    master_err!(
                                        Lifecycle,
                                        "model tool cleanup timed out after cancellation",
                                        cleanup_error,
                                    )
                                })?;
                                if let Err(cleanup_error) = cleanup
                                    && cleanup_error.kind() == ErrorKind::Lifecycle
                                {
                                    return Err(cleanup_error);
                                }
                            }
                            warn!(
                                request_id = %semantic_request_id,
                                session_id = %session_id,
                                elapsed_ms = call_started.elapsed().as_millis(),
                                "model completion timed out"
                            );
                            return Err(master_err!(Model, "model completion timed out", error,));
                        }
                    }
                }
            };
            info!(
                request_id = %semantic_request_id,
                session_id = %session_id,
                elapsed_ms = call_started.elapsed().as_millis(),
                prompt_tokens = ?usage.map(|usage| usage.prompt_tokens),
                completion_tokens = ?usage.map(|usage| usage.completion_tokens),
                total_tokens = ?usage.map(|usage| usage.total_tokens),
                "master received a model response"
            );
            // Validate the exact terminal response before persistence. Chunk
            // limits alone do not bound the final JSON envelope below Noise's
            // plaintext limit, and a durable response must always be replayable.
            encode_outbound_frame(
                &self.codec,
                &Frame::new(Message::ChatResponse(protocol::ChatResponse {
                    request_id,
                    session_id,
                    user_event: to_wire_event(outcome.event()),
                    content: content.clone(),
                })),
            )?;
            self.service
                .append_assistant_response(
                    SessionId::from_uuid(session_id),
                    semantic_request_id,
                    Timestamp::now_utc(),
                    content,
                )
                .await
                .map_err(|error| {
                    master_err!(
                        Service,
                        "master could not persist an assistant response",
                        error,
                    )
                })?
                .event()
                .clone()
        };
        let event_log::EventPayload::AssistantResponse(response) = response_event.payload() else {
            return Err(master_err!(
                Service,
                "assistant response lookup returned another event type",
            ));
        };
        Ok(Frame::new(Message::ChatResponse(protocol::ChatResponse {
            request_id,
            session_id,
            user_event: to_wire_event(outcome.event()),
            content: response.content().to_owned(),
        })))
    }

    /// Resolves one chat turn to a final assistant message, running any
    /// model-requested tool calls along the way.
    ///
    /// Each round calls the provider's non-streaming port. A
    /// [`agent::ChatOutcome::ToolCalls`] round runs every requested call
    /// (subject to the approval policy), attaches the results as one more
    /// [`agent::ToolActivity`] on the request, and calls the provider again.
    /// A [`agent::ChatOutcome::Message`] round ends the turn.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Model`] if the provider fails, if resolved tool
    /// activity cannot be attached to the request, or if the model has not
    /// produced a final message after [`MAX_TOOL_ROUNDS`] rounds. Reaching
    /// the round limit does not undo any tool call that already ran; those
    /// effects (if any) are real and are not part of Tau's durable state.
    pub(crate) async fn complete_with_tools(
        &self,
        provider: &dyn ModelProvider,
        semantic_request_id: RequestId,
        session_id: id_base::Id,
        mut request: ChatRequest,
    ) -> Result<(String, Option<agent::ChatUsage>), Error> {
        let tool_cancellation = Cancellation::default();
        let mut usage = None;
        for _round in 0..MAX_TOOL_ROUNDS {
            let outcome = provider.complete(request.clone()).await.map_err(|error| {
                warn!(
                    request_id = %semantic_request_id,
                    session_id = %session_id,
                    error = %error.message(),
                    "model provider failed"
                );
                master_err!(Model, "model provider failed", error,)
            })?;
            match outcome {
                agent::ChatOutcome::Message(response) => {
                    usage = response.usage().or(usage);
                    return Ok((response.into_content(), usage));
                }
                agent::ChatOutcome::ToolCalls(calls) => {
                    // `ChatOutcome` is public, so a provider can construct
                    // this enum variant directly and bypass its fallible
                    // constructor. Revalidate before any side effect.
                    let agent::ChatOutcome::ToolCalls(calls) =
                        agent::ChatOutcome::try_tool_calls(calls).map_err(|error| {
                            master_err!(Model, "provider tool calls are invalid", error,)
                        })?
                    else {
                        return Err(master_err!(
                            Lifecycle,
                            "tool call validation returned another outcome"
                        ));
                    };
                    let mut results = Vec::with_capacity(calls.len());
                    for call in &calls {
                        results.push(
                            Box::pin(self.run_tool_call(
                                session_id,
                                call,
                                tool_cancellation.clone(),
                            ))
                            .await?,
                        );
                    }
                    if tool_cancellation.is_cancelled() {
                        return Err(master_err!(Model, "model tool execution was cancelled"));
                    }
                    let activity = agent::ToolActivity::try_new(calls, results)
                        .map_err(|error| master_err!(Model, "tool activity is invalid", error,))?;
                    request = request.with_tool_activity(activity).map_err(|error| {
                        master_err!(Model, "tool activity exceeds request bounds", error,)
                    })?;
                }
            }
        }
        Err(master_err!(
            Model,
            "model did not produce a final response within the tool-call round limit"
        ))
    }

    /// Requests cancellation for an in-flight model tool. The caller must
    /// keep polling the enclosing generation future until it returns so the
    /// executor can terminate the process group and drain pipes. The session
    /// workspace is retained, including changes made before cancellation.
    pub(crate) fn cancel_active_tool(&self, session_id: id_base::Id) -> Result<bool, Error> {
        let Some(runtime) = self.execution.as_ref() else {
            return Ok(false);
        };
        runtime.cancel_session_execution(session_id)
    }

    /// Approves and runs one model-requested tool call.
    ///
    /// A denial or an unavailable/unknown tool is reported as a successful
    /// [`agent::ToolResult`] carrying a description, not as an [`Error`]: the
    /// model can see and react to why its call did not run. This method
    /// returns [`Err`] only if building that result itself fails.
    async fn run_tool_call(
        &self,
        session_id: id_base::Id,
        call: &agent::ToolCall,
        cancellation: Cancellation,
    ) -> Result<agent::ToolResult, Error> {
        let _active_cancellation = self
            .execution
            .as_ref()
            .map(|runtime| {
                runtime.install_execution_cancellation(
                    format!("tool/{session_id}/{}", call.id()),
                    cancellation.clone(),
                )
            })
            .transpose()?;
        if self
            .request_tool_approval(session_id, call, cancellation.clone())
            .await?
            == agent::Approval::Denied
        {
            return agent::ToolResult::try_new(call.id().clone(), "tool call was not approved")
                .map_err(|error| master_err!(Model, "tool denial result is invalid", error,));
        }
        let Some(tool) = self.tools.get(call.name()) else {
            return agent::ToolResult::try_new(
                call.id().clone(),
                format!("unknown tool: {}", call.name()),
            )
            .map_err(|error| master_err!(Model, "tool result is invalid", error,));
        };
        info!(
            session = %session_id,
            tool = %call.name(),
            "running a model-requested tool call"
        );
        if call.name() == "run_command" {
            let runtime = self
                .execution
                .as_ref()
                .ok_or_else(|| master_err!(Unavailable, "local execution is unavailable"))?;
            let text = match run_command_tool_call(runtime, session_id, call).await {
                Ok(text) => text,
                Err(error) if is_expected_execution_cancellation(&error) => return Err(error),
                Err(error) => format!("tool execution failed: {}", error.message()),
            };
            return agent::ToolResult::try_new(call.id().clone(), truncate_tool_text(text))
                .map_err(|error| master_err!(Model, "tool result is invalid", error));
        }
        agent::Tool::invoke(tool.as_ref(), call)
            .await
            .map_err(|error| master_err!(Model, "tool invocation failed", error,))
    }

    /// Generates one assistant turn, preferring the provider's streaming
    /// port and falling back to non-streaming completion when the provider
    /// has no streaming support.
    ///
    /// Returns the full accumulated content and any cumulative token usage
    /// the provider reported, streamed or not. The caller wraps this in its
    /// own deadline; this method performs no retry of its own beyond what
    /// the provider does internally.
    async fn generate_assistant_response(
        &self,
        provider: &dyn ModelProvider,
        semantic_request_id: RequestId,
        request_id: id_base::Id,
        session_id: id_base::Id,
        request: ChatRequest,
        target: AssistantStreamTarget<'_>,
    ) -> Result<(String, Option<agent::ChatUsage>), Error> {
        // A tool-enabled turn always resolves through the non-streaming
        // tool loop: token streaming has no representation for a model's
        // tool-call deltas, so a turn that may call a tool is never worth
        // starting a token stream for. The client still receives the final
        // answer as one `Message::ChatResponse` frame; it simply sees no
        // `Message::ChatResponseChunk` frames for that turn.
        if !request.tools().is_empty() {
            return self
                .complete_with_tools(provider, semantic_request_id, session_id, request)
                .await;
        }
        match provider.stream(request.clone()).await {
            Ok(stream) => {
                self.stream_assistant_response(
                    semantic_request_id,
                    request_id,
                    session_id,
                    stream,
                    target,
                )
                .await
            }
            Err(error) if error.kind() == agent::ErrorKind::Unavailable => {
                self.complete_with_tools(provider, semantic_request_id, session_id, request)
                    .await
            }
            Err(error) => {
                warn!(
                    request_id = %semantic_request_id,
                    session_id = %session_id,
                    error = %error.message(),
                    "model provider failed to start a stream"
                );
                Err(master_err!(Model, "model provider failed", error,))
            }
        }
    }

    /// Drains a provider delta stream to completion, pushing one
    /// [`Message::ChatResponseChunk`] frame per non-empty delta as it
    /// arrives. Returns the accumulated content and any cumulative token
    /// usage the provider reported on its final delta.
    ///
    /// A failed chunk send does not abort generation: once a send fails,
    /// remaining deltas are still drained from the provider (so the eventual
    /// durable commit matches what the model actually produced) but are no
    /// longer sent to this connection. The caller's own frame-send for the
    /// terminal response naturally fails afterward on the dead connection,
    /// which the existing connection loop already handles. No task is
    /// detached: draining happens in this same async call.
    ///
    /// # Errors
    ///
    /// Returns a semantic [`Error`] if the provider stream itself yields a
    /// terminal error (translated to [`ErrorKind::Model`]). The caller must
    /// not persist a durable assistant response in that case.
    async fn stream_assistant_response(
        &self,
        semantic_request_id: RequestId,
        request_id: id_base::Id,
        session_id: id_base::Id,
        mut stream: agent::re_exports::BoxStream<'_, Result<agent::ChatDelta, agent::Error>>,
        mut target: AssistantStreamTarget<'_>,
    ) -> Result<(String, Option<agent::ChatUsage>), Error> {
        let mut content = String::new();
        let mut usage = None;
        let mut sequence: u32 = 0;
        let mut client_send_failed = false;
        while let Some(item) = stream.next().await {
            let delta = item.map_err(|error| {
                warn!(
                    request_id = %semantic_request_id,
                    session_id = %session_id,
                    error = %error.message(),
                    "model provider stream failed"
                );
                master_err!(Model, "model provider failed", error,)
            })?;
            if delta.usage.is_some() {
                usage = delta.usage;
            }
            if delta.text.is_empty() {
                continue;
            }
            if delta.text.len() > protocol::MAX_CHAT_CHUNK_DELTA_BYTES {
                return Err(master_err!(
                    Resource,
                    "model response chunk exceeds the configured limit"
                ));
            }
            if delta.text.len() > protocol::MAX_CHAT_RESPONSE_CONTENT_BYTES - content.len() {
                return Err(master_err!(
                    Resource,
                    "model response exceeds the configured limit"
                ));
            }
            content.push_str(&delta.text);
            if !client_send_failed {
                let chunk = Message::ChatResponseChunk(protocol::ChatResponseChunk {
                    request_id,
                    session_id,
                    sequence,
                    delta: delta.text,
                });
                let sent = match &mut target {
                    AssistantStreamTarget::Connection(ctx) => self.send_frame_to(ctx, chunk).await,
                    AssistantStreamTarget::Frames(sender) => tokio::time::timeout(
                        self.config.io_timeout(),
                        sender.send(Frame::new(chunk)),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Transport, "chat frame delivery timed out", error)
                    })?
                    .map_err(|error| master_err!(Transport, "chat frame receiver closed", error)),
                };
                if sent.is_err() {
                    client_send_failed = true;
                }
                sequence = sequence.saturating_add(1);
            }
        }
        Ok((content, usage))
    }

    /// Encodes, encrypts, and sends one frame on an already-established
    /// connection, outside the main request/response cycle.
    pub(crate) async fn send_frame_to(
        &self,
        ctx: &mut ConnectionContext<'_>,
        message: Message,
    ) -> Result<(), Error> {
        let frame = Frame::new(message);
        let plaintext = encode_outbound_frame(&self.codec, &frame)?;
        let bytes = ctx.channel.encrypt(&plaintext).map_err(|error| {
            master_err!(SecureChannel, "master failed to encrypt response", error,)
        })?;
        ctx.writer
            .send_until(bytes.into(), operation_deadline(self.config.io_timeout()))
            .await
            .map_err(|error| master_err!(Transport, "master failed to send a response", error,))
    }
}
pub(crate) fn is_expected_execution_cancellation(error: &Error) -> bool {
    error.kind() == ErrorKind::Model && error.message() == "model tool execution was cancelled"
}
pub(crate) fn execution_event_result(
    request_id: RequestId,
    identity: id_base::CommandIdentity,
    command_result: &CommandResult,
    stdout_artifact: Option<[u8; 32]>,
    stderr_artifact: Option<[u8; 32]>,
) -> Result<event_log::ExecutionResult, Error> {
    let outcome = match command_result.status() {
        CommandStatus::Exited { code } => event_log::ExecutionOutcome::Exited { code },
        CommandStatus::TimedOut => event_log::ExecutionOutcome::TimedOut,
        CommandStatus::Cancelled => event_log::ExecutionOutcome::Cancelled,
    };
    event_log::ExecutionResult::try_new(
        request_id,
        identity,
        outcome,
        stdout_artifact,
        stderr_artifact,
        command_result.stdout_truncated(),
        command_result.stderr_truncated(),
    )
    .map_err(|error| master_err!(Service, "execution result is invalid", error,))
}

pub(crate) async fn store_execution_output(
    store: &FileBlobStore,
    bytes: &[u8],
    limit: usize,
) -> Result<Option<[u8; 32]>, Error> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let blob = Blob::new(bytes.to_vec(), limit)
        .map_err(|error| master_err!(Resource, "execution output exceeds its bound", error,))?;
    store
        .put(blob)
        .await
        .map(|digest| Some(*digest.as_bytes()))
        .map_err(|error| master_err!(Service, "execution artifact storage failed", error,))
}

pub(crate) fn execution_response_frame(
    request_id: id_base::Id,
    session_id: id_base::Id,
    event: &event_log::LogEvent,
    result: &event_log::ExecutionResult,
) -> Frame {
    let outcome = match result.outcome() {
        event_log::ExecutionOutcome::Exited { code } => protocol::ExecutionOutcome::Exited { code },
        event_log::ExecutionOutcome::TimedOut => protocol::ExecutionOutcome::TimedOut,
        event_log::ExecutionOutcome::Cancelled => protocol::ExecutionOutcome::Cancelled,
    };
    Frame::new(Message::ExecutionResponse(ExecutionResponse {
        request_id,
        session_id,
        event: to_wire_event(event),
        outcome,
        stdout_artifact: result.stdout_artifact(),
        stderr_artifact: result.stderr_artifact(),
        stdout_truncated: result.stdout_truncated(),
        stderr_truncated: result.stderr_truncated(),
    }))
}
/// Bounded deadline for one model-requested tool invocation, including
/// workspace preparation and the command itself; file changes are retained.
pub(crate) const TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(120);
/// Bounded stdout/stderr capture kept per tool invocation before truncation.
pub(crate) const TOOL_OUTPUT_LIMIT: usize = 64 * 1024;
/// Bounded total text (stdout, stderr, and status framing combined) fed back
/// to the model as one tool result.
pub(crate) const TOOL_RESULT_TEXT_LIMIT: usize = 32 * 1024;
/// Bounded number of model/tool round trips resolved for one chat turn.
/// Reaching this limit without a final message is a model-side failure to
/// converge, not a Tau resource leak: every round already ran under
/// [`TOOL_CALL_TIMEOUT`] and its processes were drained before the next round.
pub(crate) const MAX_TOOL_ROUNDS: usize = 6;

/// Builds the provider-facing definition for Tau's one built-in tool.
///
/// `run_command` runs a shell command line in the session's retained checkout.
/// Changes persist across calls, turns, cancellations, and master restarts.
pub(crate) fn run_command_tool_definition() -> Result<agent::ToolDefinition, Error> {
    agent::ToolDefinition::try_new(
        "run_command",
        "Runs a shell command line (via `/bin/sh -c`) in this session\
         's retained isolated checkout. File changes persist between calls and\
         across turns and restarts. Inspect and explicitly commit/apply changes\
         through workspace commands; cancellation preserves changes.",
        r#"{"type":"object","properties":{"command":{"type":"string","description":"a shell command line to run"}},"required":["command"],"additionalProperties":false}"#,
    )
    .map_err(|error| master_err!(Model, "run_command tool definition is invalid", error,))
}

/// The `agent::Tool` implementation backing `run_command`, bound to the
/// local execution runtime configured for this master.
pub(crate) struct RunCommandTool {
    pub(crate) definition: agent::ToolDefinition,
}

impl agent::Tool for RunCommandTool {
    fn definition(&self) -> &agent::ToolDefinition {
        &self.definition
    }

    fn invoke<'a>(
        &'a self,
        call: &'a agent::ToolCall,
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ToolResult, agent::Error>> {
        Box::pin(async move {
            agent::ToolResult::try_new(
                call.id().clone(),
                "run_command requires a bound coding session",
            )
        })
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunCommandArguments {
    command: String,
}

/// Runs a session-bound command in the retained workspace. Cancellation drains
/// the command's process group and preserves all file changes for inspection.
pub(crate) async fn run_command_tool_call(
    runtime: &ExecutionRuntime,
    session_id: id_base::Id,
    call: &agent::ToolCall,
) -> Result<String, Error> {
    let arguments: RunCommandArguments = json_base::serde_json::from_str(call.arguments())
        .map_err(|error| master_err!(Protocol, "run_command arguments are invalid", error))?;
    let cancellation = runtime
        .execution_cancellation(&format!("tool/{session_id}/{}", call.id()))?
        .ok_or_else(|| master_err!(Lifecycle, "model tool has no active cancellation state"))?;
    let command = CommandRequest::new(
        "/bin/sh",
        vec![std::ffi::OsString::from("-c"), arguments.command.into()],
        TOOL_CALL_TIMEOUT,
        TOOL_OUTPUT_LIMIT,
    )
    .map_err(|error| master_err!(Protocol, "tool command is invalid", error))?;
    let result = runtime
        .execute_session_command(session_id, command, cancellation)
        .await?;
    if result.status() == CommandStatus::Cancelled {
        return Err(master_err!(Model, "model tool execution was cancelled"));
    }
    Ok(format_tool_output(&result))
}

pub(crate) fn format_tool_output(result: &CommandResult) -> String {
    let status = match result.status() {
        CommandStatus::Exited { code: Some(code) } => format!("exit code {code}"),
        CommandStatus::Exited { code: None } => "exited with no reported code".to_owned(),
        CommandStatus::TimedOut => "timed out".to_owned(),
        CommandStatus::Cancelled => "cancelled".to_owned(),
    };
    format!(
        "status: {status}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(result.stdout()),
        String::from_utf8_lossy(result.stderr()),
    )
}

/// Truncates tool-result text to a bound safe for feeding back to the model.
pub(crate) fn truncate_tool_text(text: String) -> String {
    if text.len() <= TOOL_RESULT_TEXT_LIMIT {
        return text;
    }
    let mut truncated = text;
    while truncated.len() > TOOL_RESULT_TEXT_LIMIT {
        truncated.pop();
    }
    truncated.push_str("\n...output truncated...");
    truncated
}
