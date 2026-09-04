use crate::prelude::*;

use std::{collections::HashSet, fmt};

const MAX_TOOL_NAME_BYTES: usize = 128;
const MAX_TOOL_DESCRIPTION_BYTES: usize = 4 * 1024;
const MAX_TOOL_SCHEMA_BYTES: usize = 16 * 1024;
const MAX_TOOL_CALL_ID_BYTES: usize = 128;
const MAX_TOOL_ARGUMENTS_BYTES: usize = 64 * 1024;
const MAX_TOOL_RESULT_BYTES: usize = 64 * 1024;
const MAX_TOOL_CALLS_PER_RESPONSE: usize = 16;

/// A provider-neutral tool definition offered to a model.
///
/// `parameters_schema` is carried as opaque JSON Schema text; this type does
/// not parse or otherwise interpret it.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolDefinition {
    name: String,
    description: String,
    parameters_schema: String,
}

impl ToolDefinition {
    /// Creates a tool definition with validated bounds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `name` or `description` is
    /// empty or exceeds its byte bound, or when `parameters_schema` is empty
    /// or exceeds its byte bound.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters_schema: impl Into<String>,
    ) -> Result<Self, Error> {
        let name = name.into();
        let description = description.into();
        let parameters_schema = parameters_schema.into();
        if name.is_empty() || name.len() > MAX_TOOL_NAME_BYTES {
            return Err(agent_err!(InvalidRequest, "tool name is invalid"));
        }
        if description.is_empty() || description.len() > MAX_TOOL_DESCRIPTION_BYTES {
            return Err(agent_err!(InvalidRequest, "tool description is invalid"));
        }
        if parameters_schema.is_empty() || parameters_schema.len() > MAX_TOOL_SCHEMA_BYTES {
            return Err(agent_err!(
                InvalidRequest,
                "tool parameters schema is invalid"
            ));
        }
        Ok(Self {
            name,
            description,
            parameters_schema,
        })
    }

    /// Returns the tool's stable name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the tool's human-readable description.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// Returns the tool's JSON Schema parameters text.
    pub fn parameters_schema(&self) -> &str {
        &self.parameters_schema
    }
}

impl fmt::Debug for ToolDefinition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolDefinition")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// A validated correlation id for one [`ToolCall`] and its matching
/// [`ToolResult`].
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct ToolCallId(String);

impl ToolCallId {
    /// Creates a tool call id with validated bounds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidResponse`] when `id` is empty or exceeds
    /// its byte bound.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new(id: impl Into<String>) -> Result<Self, Error> {
        let id = id.into();
        if id.is_empty() || id.len() > MAX_TOOL_CALL_ID_BYTES {
            return Err(agent_err!(InvalidResponse, "tool call id is invalid"));
        }
        Ok(Self(id))
    }

    /// Borrows the validated id text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ToolCallId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, formatter)
    }
}

impl fmt::Display for ToolCallId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

impl From<ToolCallId> for String {
    fn from(id: ToolCallId) -> Self {
        id.0
    }
}

/// A model-requested invocation of one tool.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolCall {
    id: ToolCallId,
    name: String,
    arguments: String,
}

impl ToolCall {
    /// Creates a tool call with validated bounds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidResponse`] when `id` or `name` is empty or
    /// exceeds its byte bound, or when `arguments` exceeds its byte bound.
    /// Empty `arguments` is accepted (a tool invoked with no parameters).
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new(
        id: impl Into<String>,
        name: impl Into<String>,
        arguments: impl Into<String>,
    ) -> Result<Self, Error> {
        let id = ToolCallId::try_new(id)?;
        let name = name.into();
        let arguments = arguments.into();
        if name.is_empty() || name.len() > MAX_TOOL_NAME_BYTES {
            return Err(agent_err!(InvalidResponse, "tool call name is invalid"));
        }
        if arguments.len() > MAX_TOOL_ARGUMENTS_BYTES {
            return Err(agent_err!(
                InvalidResponse,
                "tool call arguments are too large"
            ));
        }
        Ok(Self {
            id,
            name,
            arguments,
        })
    }

    /// Returns the provider-assigned call correlation id.
    pub fn id(&self) -> &ToolCallId {
        &self.id
    }

    /// Returns the requested tool's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the call's raw JSON argument text.
    pub fn arguments(&self) -> &str {
        &self.arguments
    }
}

impl fmt::Debug for ToolCall {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolCall")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("arguments_bytes", &self.arguments.len())
            .finish()
    }
}

/// A caller-produced outcome of running one [`ToolCall`].
#[derive(Clone, Eq, PartialEq)]
pub struct ToolResult {
    call_id: ToolCallId,
    content: String,
}

impl ToolResult {
    /// Creates a tool result with validated bounds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `call_id` is empty or
    /// exceeds its byte bound, or when `content` exceeds its byte bound.
    /// Empty `content` is accepted (a tool that produced no output). On the
    /// oversized-content error, `content` is dropped; call
    /// [`ToolResult::try_new_or_recover`] instead when the caller wants the
    /// value back to truncate and retry.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new(call_id: impl Into<String>, content: impl Into<String>) -> Result<Self, Error> {
        let call_id = ToolCallId::try_new(call_id)
            .map_err(|_error| agent_err!(InvalidRequest, "tool result call id is invalid"))?;
        let content = content.into();
        if content.len() > MAX_TOOL_RESULT_BYTES {
            return Err(agent_err!(
                InvalidRequest,
                "tool result content is too large"
            ));
        }
        Ok(Self { call_id, content })
    }

    /// Creates a tool result, returning `content` back to the caller on
    /// failure instead of dropping it.
    ///
    /// This is the same validation as [`ToolResult::try_new`]; use it when
    /// the caller wants to truncate oversized content and retry rather than
    /// losing it on the first failure.
    ///
    /// # Errors
    ///
    /// Returns `(content, error)` with the same [`ErrorKind`]s as
    /// [`ToolResult::try_new`].
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new_or_recover(
        call_id: impl Into<String>,
        content: impl Into<String>,
    ) -> Result<Self, (String, Error)> {
        let call_id = match ToolCallId::try_new(call_id) {
            Ok(call_id) => call_id,
            Err(_error) => {
                return Err((
                    content.into(),
                    agent_err!(InvalidRequest, "tool result call id is invalid"),
                ));
            }
        };
        let content = content.into();
        if content.len() > MAX_TOOL_RESULT_BYTES {
            return Err((
                content,
                agent_err!(InvalidRequest, "tool result content is too large"),
            ));
        }
        Ok(Self { call_id, content })
    }

    /// Returns the id of the [`ToolCall`] this result answers.
    pub fn call_id(&self) -> &ToolCallId {
        &self.call_id
    }

    /// Returns the tool's reported output text.
    pub fn content(&self) -> &str {
        &self.content
    }
}

impl fmt::Debug for ToolResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolResult")
            .field("call_id", &self.call_id)
            .field("content_bytes", &self.content.len())
            .finish()
    }
}

/// One resolved round of tool use: the calls a model requested and their
/// matching results.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolActivity {
    calls: Vec<ToolCall>,
    results: Vec<ToolResult>,
}

impl ToolActivity {
    /// Pairs model tool calls with their results.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `calls` is empty, when
    /// `calls` and `results` differ in length, or when `results` does not
    /// contain exactly one entry whose `call_id` matches each call's `id`.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any input.
    pub fn try_new(calls: Vec<ToolCall>, results: Vec<ToolResult>) -> Result<Self, Error> {
        if calls.is_empty() {
            return Err(agent_err!(InvalidRequest, "tool activity has no calls"));
        }
        if calls.len() != results.len() {
            return Err(agent_err!(
                InvalidRequest,
                "tool activity results do not match its calls"
            ));
        }
        let call_ids: HashSet<_> = calls.iter().map(ToolCall::id).collect();
        if call_ids.len() != calls.len() {
            return Err(agent_err!(
                InvalidRequest,
                "tool activity contains duplicate call ids"
            ));
        }
        let result_ids: HashSet<_> = results.iter().map(ToolResult::call_id).collect();
        if result_ids.len() != results.len() || result_ids != call_ids {
            return Err(agent_err!(
                InvalidRequest,
                "tool activity results do not map one-to-one to its calls"
            ));
        }
        Ok(Self { calls, results })
    }

    /// Returns the calls the model requested, in requested order.
    pub fn calls(&self) -> &[ToolCall] {
        &self.calls
    }

    /// Returns the results, one per call.
    pub fn results(&self) -> &[ToolResult] {
        &self.results
    }
}

impl fmt::Debug for ToolActivity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolActivity")
            .field("calls", &self.calls.len())
            .finish()
    }
}

/// An outcome returned by [`crate::ModelProvider::complete`]: either a final
/// assistant message, or one or more tool calls the caller must resolve and
/// feed back via [`crate::ChatRequest::with_tool_activity`] before calling
/// the provider again for the same logical turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChatOutcome {
    Message(crate::ChatResponse),
    ToolCalls(Vec<ToolCall>),
}

impl ChatOutcome {
    /// Validates and wraps a non-empty, bounded set of requested tool calls.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidResponse`] when `tool_calls` is empty,
    /// exceeds the maximum number of calls accepted per response, or contains
    /// duplicate provider call ids.
    pub fn try_tool_calls(tool_calls: Vec<ToolCall>) -> Result<Self, Error> {
        if tool_calls.is_empty() {
            return Err(agent_err!(
                InvalidResponse,
                "provider returned no tool calls"
            ));
        }
        if tool_calls.len() > MAX_TOOL_CALLS_PER_RESPONSE {
            return Err(agent_err!(
                InvalidResponse,
                "provider returned too many tool calls"
            ));
        }
        if tool_calls
            .iter()
            .map(ToolCall::id)
            .collect::<HashSet<_>>()
            .len()
            != tool_calls.len()
        {
            return Err(agent_err!(
                InvalidResponse,
                "provider returned duplicate tool call ids"
            ));
        }
        Ok(Self::ToolCalls(tool_calls))
    }
}

/// An executable capability a model may invoke by name.
pub trait Tool: Send + Sync {
    /// Returns this tool's provider-facing definition.
    fn definition(&self) -> &ToolDefinition;

    /// Runs one model-requested invocation of this tool.
    ///
    /// # Errors
    ///
    /// Returns a semantic [`Error`] only for a failure the caller cannot
    /// usefully report back to the model as tool output (an internal
    /// invariant violation). An ordinary execution failure (the invoked
    /// command failed, timed out, or was rejected) is reported as a
    /// successful [`ToolResult`] carrying a description of that failure, so
    /// the model can see and react to it.
    ///
    /// Dropping the returned future is the cancellation boundary; the caller
    /// owns any deadline. Implementations must not detach work: any task or
    /// resource created for this invocation remains owned by the returned
    /// future until it finishes or is explicitly cleaned up.
    fn invoke<'a>(&'a self, call: &'a ToolCall) -> base::BoxFuture<'a, Result<ToolResult, Error>>;
}

/// The outcome of evaluating an [`ApprovalPolicy`] against one tool call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval {
    Approved,
    Denied,
}

/// Approves or denies one model-requested tool call before it runs.
pub trait ApprovalPolicy: Send + Sync {
    /// Reports whether `call` may run.
    fn approve(&self, call: &ToolCall) -> Approval;
}

/// An [`ApprovalPolicy`] that approves every call unconditionally.
///
/// This is an MVP stand-in for interactive or human-in-the-loop approval. It
/// must only gate tools whose effects are already sandboxed or otherwise
/// bounded by the caller.
#[derive(Clone, Copy, Debug, Default)]
pub struct AutoApprove;

impl ApprovalPolicy for AutoApprove {
    fn approve(&self, _call: &ToolCall) -> Approval {
        Approval::Approved
    }
}
