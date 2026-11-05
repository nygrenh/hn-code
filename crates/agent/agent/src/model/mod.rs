use crate::prelude::*;

use crate::context::{tool_activity_bytes, tool_definitions_bytes};

use std::fmt;

const MAX_REQUEST_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
pub(crate) const MAX_HISTORY_TURNS: usize = 40;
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

    /// Creates a history turn with an explicit UTF-8 byte cap, returning
    /// whether the content was shortened at a character boundary.
    ///
    /// This is intended for retaining large assistant output as context. The
    /// retained value is a prefix; callers must use the returned flag to
    /// surface that omission. `max_bytes` must be between 1 and 64 KiB.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `max_bytes` is outside its
    /// allowed range or the content is empty. No partial turn is returned.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new_truncated(
        role: ChatRole,
        content: impl Into<String>,
        max_bytes: usize,
    ) -> Result<(Self, bool), Error> {
        if max_bytes == 0 || max_bytes > MAX_REQUEST_BYTES {
            return Err(agent_err!(
                InvalidRequest,
                "history turn byte limit is invalid"
            ));
        }
        let content = content.into();
        let mut retained = String::new();
        for character in content.chars() {
            if retained.len().saturating_add(character.len_utf8()) > max_bytes {
                break;
            }
            retained.push(character);
        }
        let was_truncated = retained.len() != content.len();
        let turn = Self::try_new(role, retained)?;
        Ok((turn, was_truncated))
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
    workspace_context: Option<String>,
    tools: Vec<ToolDefinition>,
    tool_activity: Vec<ToolActivity>,
    context_budget: Option<ContextBudget>,
    reserved_context_bytes: usize,
    omitted_history_turns: usize,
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
            workspace_context: None,
            tools: Vec::new(),
            tool_activity: Vec::new(),
            context_budget: None,
            reserved_context_bytes: 0,
            omitted_history_turns: 0,
        })
    }

    /// Creates a request under an explicit byte budget, keeping the newest
    /// contiguous suffix of complete adjacent user/assistant history pairs.
    ///
    /// `reserved_context_bytes` reserves space for workspace context that will
    /// be attached with [`ChatRequest::with_workspace_context`]. When attached,
    /// its actual byte length replaces this reservation. Tool definitions and
    /// activity are measured separately from their actual text. The current
    /// message is kept intact. If it plus the reservation cannot fit, this
    /// returns an error; it never truncates the current request. History is
    /// omitted only as whole pairs, oldest first. A malformed or incomplete
    /// trailing pair is not retained.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] for invalid current content or
    /// when the current message, reservation, and retained context cannot fit.
    /// No partial request is returned and no external state is changed.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new_bounded(
        request_id: RequestId,
        history: Vec<ChatTurn>,
        content: impl Into<String>,
        budget: ContextBudget,
        reserved_context_bytes: usize,
    ) -> Result<Self, Error> {
        let content = content.into();
        validate_request_content(&content)?;
        let (selected, omitted_history_turns) =
            budget.select_history(&history, content.len(), reserved_context_bytes)?;
        let request = Self {
            request_id,
            omitted_history_turns,
            history: selected,
            content,
            workspace_context: None,
            tools: Vec::new(),
            tool_activity: Vec::new(),
            context_budget: Some(budget),
            reserved_context_bytes,
        };
        request.validate_context_budget()?;
        Ok(request)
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

    /// Borrows the separately attached workspace summary, if present.
    pub fn workspace_context(&self) -> Option<&str> {
        self.workspace_context.as_deref()
    }

    /// Attaches validated workspace context to this request.
    ///
    /// If bounded construction reserved workspace bytes, the actual text must
    /// fit in that reservation. The reservation is then replaced by the
    /// actual text length in aggregate accounting. Without a reservation, the
    /// actual text is still checked against the total request budget.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when the text is empty, exceeds
    /// 64 KiB, exceeds its reservation, or makes the request exceed its
    /// configured budget. No partial request is returned.
    ///
    /// # Panics
    ///
    /// This method does not panic for any UTF-8 string input.
    pub fn with_workspace_context(mut self, context: impl Into<String>) -> Result<Self, Error> {
        let context = context.into();
        if context.is_empty() || context.len() > MAX_REQUEST_BYTES {
            return Err(agent_err!(InvalidRequest, "workspace context is invalid"));
        }
        if self.reserved_context_bytes > 0 && context.len() > self.reserved_context_bytes {
            return Err(agent_err!(
                InvalidRequest,
                "workspace context exceeds reservation"
            ));
        }
        self.workspace_context = Some(context);
        self.reserved_context_bytes = 0;
        self.validate_context_budget()?;
        Ok(self)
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
    /// maximum number of tools accepted per request, contains a duplicate
    /// tool name, or exceeds this request's configured aggregate byte budget.
    /// On error, no request is returned.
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
        self.validate_context_budget()?;
        Ok(self)
    }

    /// Borrows the tools available for the model to call on this request.
    pub fn tools(&self) -> &[ToolDefinition] {
        &self.tools
    }

    /// Returns measured UTF-8 context usage, including caller reservations.
    pub fn context_stats(&self) -> ContextStats {
        let history_bytes = self
            .history
            .iter()
            .map(|turn| turn.content.len())
            .sum::<usize>();
        let tool_text_bytes = tool_definitions_bytes(&self.tools)
            .saturating_add(tool_activity_bytes(&self.tool_activity));
        let workspace_context_bytes = self.workspace_context.as_ref().map_or(0, String::len);
        ContextStats {
            current_message_bytes: self.content.len(),
            history_turns: self.history.len(),
            history_bytes,
            tool_text_bytes,
            workspace_context_bytes,
            reserved_context_bytes: self.reserved_context_bytes,
            total_input_bytes: self
                .content
                .len()
                .saturating_add(history_bytes)
                .saturating_add(tool_text_bytes)
                .saturating_add(workspace_context_bytes)
                .saturating_add(self.reserved_context_bytes),
            omitted_history_turns: self.omitted_history_turns,
        }
    }

    /// Appends one resolved round of tool use, in the order it happened.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when this request already
    /// carries the maximum number of tool-activity rounds or when adding this
    /// round exceeds the configured aggregate input or tool-text budget. On
    /// error, no request is returned.
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub fn with_tool_activity(mut self, activity: ToolActivity) -> Result<Self, Error> {
        if self.tool_activity.len() >= MAX_TOOL_ACTIVITY_ROUNDS {
            return Err(agent_err!(InvalidRequest, "too many tool-activity rounds"));
        }
        self.tool_activity.push(activity);
        self.validate_context_budget()?;
        Ok(self)
    }

    /// Borrows the resolved tool-activity rounds so far, oldest first.
    pub fn tool_activity(&self) -> &[ToolActivity] {
        &self.tool_activity
    }

    /// Checks provider-owned text, such as its configured system prompt,
    /// against the remaining aggregate context allowance. Byte counts cover
    /// UTF-8 text, not tokens or wire-envelope overhead. Legacy requests
    /// without a context budget retain their constructor policy.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidRequest`] if the additional text cannot
    /// fit. Validation is read-only, does not block, and has no side effects.
    ///
    /// # Panics
    /// Does not panic for any byte count.
    pub fn validate_provider_context(&self, additional_text_bytes: usize) -> Result<(), Error> {
        if let Some(budget) = self.context_budget
            && self
                .context_stats()
                .total_input_bytes
                .saturating_add(additional_text_bytes)
                > budget.max_input_bytes()
        {
            return Err(agent_err!(
                InvalidRequest,
                "provider text exceeds context budget"
            ));
        }
        Ok(())
    }

    fn validate_context_budget(&self) -> Result<(), Error> {
        let Some(budget) = self.context_budget else {
            return Ok(());
        };
        let stats = self.context_stats();
        if stats.tool_text_bytes > budget.max_tool_text_bytes() {
            return Err(agent_err!(
                InvalidRequest,
                "tool context exceeds byte budget"
            ));
        }
        if stats.history_turns > budget.max_history_turns()
            || stats.total_input_bytes > budget.max_input_bytes()
        {
            return Err(agent_err!(InvalidRequest, "request exceeds context budget"));
        }
        Ok(())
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
