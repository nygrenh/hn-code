use crate::prelude::*;

use std::fmt;

const MAX_REQUEST_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_HISTORY_TURNS: usize = 40;
const MAX_HISTORY_BYTES: usize = 192 * 1024;
const MAX_TOOLS: usize = 16;
const MAX_TOOL_ACTIVITY_ROUNDS: usize = 8;

/// Who spoke a prior turn in a chat history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChatRole {
    User,
    Assistant,
}

/// One validated prior turn of conversation history.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChatTurn {
    role: ChatRole,
    content: String,
}

impl ChatTurn {
    /// Creates a turn with validated text.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `content` is empty or
    /// exceeds 64 KiB in UTF-8 bytes. Whitespace-only content is accepted.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new(role: ChatRole, content: impl Into<String>) -> Result<Self, Error> {
        let content = content.into();
        validate_request_content(&content)?;

        Ok(Self { role, content })
    }

    /// Returns who spoke this turn.
    pub const fn role(&self) -> ChatRole {
        self.role
    }

    /// Borrows this turn's validated text.
    pub fn content(&self) -> &str {
        &self.content
    }
}

/// A validated request sent to a model provider.
#[derive(Clone, Eq, PartialEq)]
pub struct ChatRequest {
    request_id: RequestId,
    history: Vec<ChatTurn>,
    content: String,
    tools: Vec<ToolDefinition>,
    tool_activity: Vec<ToolActivity>,
}

impl ChatRequest {
    /// Creates a request with validated text, prior history, and a local
    /// correlation id.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `content` is empty or
    /// exceeds 64 KiB in UTF-8 bytes, when `history` has more than
    /// [`MAX_HISTORY_TURNS`] turns, or when the summed byte length of
    /// `history` turns exceeds [`MAX_HISTORY_BYTES`]. Whitespace-only
    /// content is accepted. This constructor has no side effects and leaves
    /// no partially-created request on error.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new(
        request_id: RequestId,
        history: Vec<ChatTurn>,
        content: impl Into<String>,
    ) -> Result<Self, Error> {
        let content = content.into();
        validate_request_content(&content)?;
        validate_history(&history)?;

        Ok(Self {
            request_id,
            history,
            content,
            tools: Vec::new(),
            tool_activity: Vec::new(),
        })
    }

    /// Returns the local correlation id.
    pub const fn request_id(&self) -> RequestId {
        self.request_id
    }

    /// Borrows the validated prior turns, oldest first.
    pub fn history(&self) -> &[ChatTurn] {
        &self.history
    }

    /// Borrows the validated request text.
    pub fn content(&self) -> &str {
        &self.content
    }

    /// Consumes the request and returns its validated text.
    pub fn into_content(self) -> String {
        self.content
    }

    /// Attaches the tools available for the model to call on this request.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `tools` has more than the
    /// maximum number of tools accepted per request or contains a duplicate
    /// tool name.
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub fn with_tools(mut self, tools: Vec<ToolDefinition>) -> Result<Self, Error> {
        if tools.len() > MAX_TOOLS {
            return Err(agent_err!(InvalidRequest, "too many tools"));
        }
        for (index, tool) in tools.iter().enumerate() {
            if tools
                .iter()
                .take(index)
                .any(|earlier| earlier.name() == tool.name())
            {
                return Err(agent_err!(InvalidRequest, "duplicate tool name"));
            }
        }
        self.tools = tools;
        Ok(self)
    }

    /// Borrows the tools available for the model to call on this request.
    pub fn tools(&self) -> &[ToolDefinition] {
        &self.tools
    }

    /// Appends one resolved round of tool use, in the order it happened.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when this request already
    /// carries the maximum number of tool-activity rounds.
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub fn with_tool_activity(mut self, activity: ToolActivity) -> Result<Self, Error> {
        if self.tool_activity.len() >= MAX_TOOL_ACTIVITY_ROUNDS {
            return Err(agent_err!(InvalidRequest, "too many tool-activity rounds"));
        }
        self.tool_activity.push(activity);
        Ok(self)
    }

    /// Borrows the resolved tool-activity rounds so far, oldest first.
    pub fn tool_activity(&self) -> &[ToolActivity] {
        &self.tool_activity
    }
}

impl fmt::Debug for ChatRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChatRequest")
            .field("request_id", &self.request_id)
            .field("history_turns", &self.history.len())
            .field(
                "history_bytes",
                &self
                    .history
                    .iter()
                    .map(|turn| turn.content.len())
                    .sum::<usize>(),
            )
            .field("content_bytes", &self.content.len())
            .field("tools", &self.tools.len())
            .field("tool_activity_rounds", &self.tool_activity.len())
            .finish()
    }
}

/// Token accounting reported by a model provider for one completion.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ChatUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

/// A validated text response returned by a model provider.
#[derive(Clone, Eq, PartialEq)]
pub struct ChatResponse {
    content: String,
    usage: Option<ChatUsage>,
}

impl ChatResponse {
    /// Creates a response with validated text.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidResponse`] when `content` is empty or
    /// exceeds 256 KiB in UTF-8 bytes. Whitespace-only content is accepted.
    /// This constructor has no side effects and leaves no partially-created
    /// response on error.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new(content: impl Into<String>) -> Result<Self, Error> {
        let content = content.into();
        validate_response_content(&content)?;

        Ok(Self {
            content,
            usage: None,
        })
    }

    /// Attaches token usage reported alongside this response.
    #[must_use]
    pub const fn with_usage(mut self, usage: ChatUsage) -> Self {
        self.usage = Some(usage);
        self
    }

    /// Borrows the validated response text.
    pub fn content(&self) -> &str {
        &self.content
    }

    /// Returns the token usage reported for this response, if any.
    pub const fn usage(&self) -> Option<ChatUsage> {
        self.usage
    }

    /// Consumes the response and returns its validated text.
    pub fn into_content(self) -> String {
        self.content
    }
}

impl fmt::Debug for ChatResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChatResponse")
            .field("content_bytes", &self.content.len())
            .field("usage", &self.usage)
            .finish()
    }
}

/// One incremental fragment of assistant text from a streaming completion.
///
/// `usage` is set only on a provider's final delta, if the provider reports
/// cumulative token usage for the completed stream; every other delta leaves
/// it `None`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChatDelta {
    pub text: String,
    pub usage: Option<ChatUsage>,
}

/// A provider-neutral asynchronous completion port.
pub trait ModelProvider: Send + Sync {
    /// Completes one request using this provider.
    ///
    /// When `request` carries tools, the returned [`ChatOutcome`] may be
    /// [`ChatOutcome::ToolCalls`] instead of a final message; the caller
    /// resolves those calls, attaches the result via
    /// [`ChatRequest::with_tool_activity`], and calls `complete` again for
    /// the same logical turn.
    ///
    /// # Errors
    ///
    /// The implementation returns a semantic [`ErrorKind`] with any
    /// available source chain preserved. This port does not prescribe how a
    /// provider maps its failures to those categories.
    ///
    /// Dropping the returned future is the cancellation boundary. Callers own
    /// the deadline and must wrap the future in their timeout policy. There
    /// is no retry or idempotency guarantee at this port, and implementations
    /// must document their concurrency behavior.
    ///
    /// Cancellation is observed at provider-defined I/O or scheduling points.
    /// Implementations must not detach work from the returned future: any
    /// task or resource created for this completion remains owned by that
    /// future until it finishes or is explicitly cleaned up. A provider may
    /// have an externally-visible request whose outcome is uncertain when
    /// cancellation races with submission; callers must not retry such a
    /// request without the provider's idempotency policy.
    ///
    /// The port itself does not persist Tau state, so cancellation leaves no
    /// local partial commit. Provider-side effects and cleanup guarantees are
    /// implementation-specific and belong in the adapter's contract.
    fn complete<'a>(
        &'a self,
        request: ChatRequest,
    ) -> base::BoxFuture<'a, Result<ChatOutcome, Error>>;

    /// Streams a completion as incremental text deltas.
    ///
    /// # Errors
    ///
    /// The outer future fails the same way [`ModelProvider::complete`] does
    /// for any failure before the first delta is available (connecting,
    /// authentication, malformed setup). Once the returned stream has
    /// started, each yielded `Result` carries its own semantic [`ErrorKind`];
    /// a mid-stream error is terminal for that stream (no further items
    /// follow it) but does not fail the outer future retroactively.
    ///
    /// The default implementation returns [`ErrorKind::Unavailable`] without
    /// performing any I/O, signaling that this provider has no streaming
    /// support; callers fall back to [`ModelProvider::complete`].
    ///
    /// Dropping the returned future, or the yielded stream, is the
    /// cancellation boundary; callers own any deadline. Implementations must
    /// not detach work: any task or resource created for this stream remains
    /// owned by the stream until it finishes, is fully drained, or is
    /// dropped. There is no retry or idempotency guarantee once the stream
    /// has yielded its first item; a caller that has already observed a
    /// delta must not blindly retry the whole request.
    ///
    /// The port itself does not persist Tau state, so cancellation leaves no
    /// local partial commit. Provider-side effects and cleanup guarantees are
    /// implementation-specific and belong in the adapter's contract.
    fn stream<'a>(
        &'a self,
        request: ChatRequest,
    ) -> base::BoxFuture<'a, Result<base::BoxStream<'a, Result<ChatDelta, Error>>, Error>> {
        let _ = request;
        Box::pin(async move {
            Err(agent_err!(
                Unavailable,
                "provider does not support streaming"
            ))
        })
    }
}

fn validate_history(history: &[ChatTurn]) -> Result<(), Error> {
    if history.len() > MAX_HISTORY_TURNS {
        return Err(agent_err!(InvalidRequest, "history has too many turns"));
    }
    let total_bytes: usize = history.iter().map(|turn| turn.content.len()).sum();
    if total_bytes > MAX_HISTORY_BYTES {
        return Err(agent_err!(InvalidRequest, "history is too large"));
    }
    Ok(())
}

fn validate_request_content(content: &str) -> Result<(), Error> {
    if content.is_empty() {
        return Err(agent_err!(InvalidRequest, "request content is empty"));
    }
    if content.len() > MAX_REQUEST_BYTES {
        return Err(agent_err!(InvalidRequest, "request content is too large"));
    }
    Ok(())
}

fn validate_response_content(content: &str) -> Result<(), Error> {
    if content.is_empty() {
        return Err(agent_err!(InvalidResponse, "response content is empty"));
    }
    if content.len() > MAX_RESPONSE_BYTES {
        return Err(agent_err!(InvalidResponse, "response content is too large"));
    }
    Ok(())
}
