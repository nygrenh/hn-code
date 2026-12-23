use crate::prelude::*;

use id_base::TurnId;
use std::{collections::HashSet, fmt, num::NonZeroU32};

const MAX_PROVIDER_CALL_ID_BYTES: usize = 128;

/// Largest accepted [`ChatRequest`], in bytes of text across all its parts.
pub const MAX_CHAT_REQUEST_BYTES: usize = 8 * 1024 * 1024;

/// Most tools one [`ChatRequest`] may offer.
pub const MAX_TOOLS_PER_REQUEST: usize = 128;

/// Identifies one model call: the same `(turn, round)` as `ModelCallStarted`.
///
/// Adapters use it for diagnostics only and never send it to the provider.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ModelCallRef {
    turn_id: TurnId,
    round: u32,
}

impl ModelCallRef {
    /// Names round `round` of turn `turn_id`.
    pub const fn new(turn_id: TurnId, round: u32) -> Self {
        Self { turn_id, round }
    }

    /// Returns the turn.
    pub const fn turn_id(&self) -> TurnId {
        self.turn_id
    }

    /// Returns the round within the turn.
    pub const fn round(&self) -> u32 {
        self.round
    }
}

/// A provider-assigned tool call id.
///
/// Distinct from hn-code's own `id_base::ToolCallId`, which the actor assigns when
/// it records the call.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct ProviderCallId(String);

impl ProviderCallId {
    /// Validates an id.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `id` is empty or exceeds the
    /// `ToolCallRequested.provider_call_id` bound. No side effects.
    pub fn try_new(id: impl Into<String>) -> Result<Self, Error> {
        let id = id.into();
        if id.is_empty() || id.len() > MAX_PROVIDER_CALL_ID_BYTES {
            return Err(agent_err!(InvalidRequest, "provider call id is invalid"));
        }
        Ok(Self(id))
    }

    /// Borrows the id text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for ProviderCallId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ProviderCallId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, formatter)
    }
}

impl fmt::Display for ProviderCallId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

/// A tool call the model made in an earlier round.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolCallRequest {
    id: ProviderCallId,
    name: ToolName,
    arguments: ToolArgs,
}

impl ToolCallRequest {
    /// Pairs a call id with its tool and exact argument text.
    pub const fn new(id: ProviderCallId, name: ToolName, arguments: ToolArgs) -> Self {
        Self {
            id,
            name,
            arguments,
        }
    }

    /// Returns the provider's call id.
    pub const fn id(&self) -> &ProviderCallId {
        &self.id
    }

    /// Returns the requested tool.
    pub const fn name(&self) -> &ToolName {
        &self.name
    }

    /// Returns the provider's exact argument text.
    pub const fn arguments(&self) -> &ToolArgs {
        &self.arguments
    }
}

/// One finished block of an assistant message.
#[derive(Clone, Eq, PartialEq)]
pub struct ChatBlock {
    /// Block kind.
    pub kind: BlockKind,
    /// Block text.
    pub text: String,
}

impl fmt::Debug for ChatBlock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChatBlock")
            .field("kind", &self.kind)
            .field("text_bytes", &self.text.len())
            .finish()
    }
}

/// One message of the conversation sent to a provider. Validated by [`ChatRequest`].
#[derive(Clone, Eq, PartialEq)]
pub enum ChatMessage {
    /// A user message, or a steer at its position.
    User {
        /// Non-empty text.
        text: String,
    },
    /// One earlier assistant round.
    Assistant {
        /// Finished blocks, in order.
        blocks: Vec<ChatBlock>,
        /// Tool calls requested in that round, in order.
        tool_calls: Vec<ToolCallRequest>,
        /// Opaque provider state of that round, sent back verbatim.
        replay: Option<ReplayState>,
    },
    /// The result of one tool call, sent back to the model.
    ToolResult {
        /// The call this answers.
        call_id: ProviderCallId,
        /// Result text, possibly empty.
        content: String,
    },
}

impl fmt::Debug for ChatMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::User { text } => formatter
                .debug_struct("User")
                .field("text_bytes", &text.len())
                .finish(),
            Self::Assistant {
                blocks,
                tool_calls,
                replay,
            } => formatter
                .debug_struct("Assistant")
                .field("blocks", blocks)
                .field("tool_calls", tool_calls)
                .field("replay", replay)
                .finish(),
            Self::ToolResult { call_id, content } => formatter
                .debug_struct("ToolResult")
                .field("call_id", call_id)
                .field("content_bytes", &content.len())
                .finish(),
        }
    }
}

/// The unvalidated parts of a [`ChatRequest`].
#[derive(Clone)]
pub struct ChatRequestParts {
    /// Which model call this is.
    pub call: ModelCallRef,
    /// System prompt, if any.
    pub system: Option<String>,
    /// The conversation, oldest first.
    pub messages: Vec<ChatMessage>,
    /// Tools offered to the model.
    pub tools: Vec<ToolDescriptor>,
}

impl fmt::Debug for ChatRequestParts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChatRequestParts")
            .field("call", &self.call)
            .field("system_bytes", &self.system.as_ref().map(String::len))
            .field("messages", &self.messages)
            .field("tools", &self.tools)
            .finish()
    }
}

/// Output tokens a request leaves free in the model's context window. Never zero.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct OutputRoom(NonZeroU32);

impl OutputRoom {
    /// Wraps a token count; `None` for zero.
    pub const fn new(tokens: u32) -> Option<Self> {
        match NonZeroU32::new(tokens) {
            Some(tokens) => Some(Self(tokens)),
            None => None,
        }
    }

    /// Returns the token count.
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// A validated request for one model round. Context selection happens before this.
#[derive(Clone, Eq, PartialEq)]
pub struct ChatRequest {
    call: ModelCallRef,
    system: Option<String>,
    messages: Vec<ChatMessage>,
    tools: Vec<ToolDescriptor>,
    input_bytes: usize,
    output_room: Option<OutputRoom>,
}

impl ChatRequest {
    /// Validates the parts.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::ContextTooLarge`] when the text exceeds
    /// [`MAX_CHAT_REQUEST_BYTES`]. Returns [`ErrorKind::InvalidRequest`] when
    /// `messages` is empty, a user message or the system prompt is empty, an
    /// assistant message has no content, there are more than
    /// [`MAX_TOOLS_PER_REQUEST`] tools or two with one name, or tool results do
    /// not answer each call of the preceding assistant message exactly once.
    /// Replay state counts toward the size but is not content. Its format is
    /// not checked against the provider here.
    /// A provider's own limits are not known here. No side effects.
    pub fn try_new(parts: ChatRequestParts) -> Result<Self, Error> {
        let ChatRequestParts {
            call,
            system,
            messages,
            tools,
        } = parts;
        if messages.is_empty() {
            return Err(agent_err!(InvalidRequest, "request has no messages"));
        }
        if system.as_ref().is_some_and(String::is_empty) {
            return Err(agent_err!(InvalidRequest, "system prompt is empty"));
        }
        validate_tools(&tools)?;
        validate_conversation(&messages)?;
        let message_total = messages
            .iter()
            .map(message_bytes)
            .fold(0, usize::saturating_add);
        let tool_total = tools
            .iter()
            .map(descriptor_bytes)
            .fold(0, usize::saturating_add);
        let input_bytes = system
            .as_ref()
            .map_or(0, String::len)
            .saturating_add(message_total)
            .saturating_add(tool_total);
        if input_bytes > MAX_CHAT_REQUEST_BYTES {
            return Err(agent_err!(
                ContextTooLarge,
                "request exceeds the size bound"
            ));
        }
        Ok(Self {
            call,
            system,
            messages,
            tools,
            input_bytes,
            output_room: None,
        })
    }

    /// Tells the provider how much room the reply has. Not a limit the user set.
    #[must_use]
    pub const fn with_output_room(mut self, room: Option<OutputRoom>) -> Self {
        self.output_room = room;
        self
    }

    /// Returns the room for the reply; `None` when it is not known.
    pub const fn output_room(&self) -> Option<OutputRoom> {
        self.output_room
    }

    /// Returns which model call this is.
    pub const fn call(&self) -> ModelCallRef {
        self.call
    }

    /// Returns the system prompt, if any.
    pub fn system(&self) -> Option<&str> {
        self.system.as_deref()
    }

    /// Returns the conversation, oldest first.
    pub fn messages(&self) -> &[ChatMessage] {
        &self.messages
    }

    /// Returns the tools offered to the model.
    pub fn tools(&self) -> &[ToolDescriptor] {
        &self.tools
    }

    /// Returns the bytes of text in this request, recorded as `context_bytes`.
    pub const fn input_bytes(&self) -> usize {
        self.input_bytes
    }
}

impl fmt::Debug for ChatRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChatRequest")
            .field("call", &self.call)
            .field("messages", &self.messages.len())
            .field("tools", &self.tools.len())
            .field("input_bytes", &self.input_bytes)
            .field("output_room", &self.output_room)
            .finish()
    }
}

fn validate_tools(tools: &[ToolDescriptor]) -> Result<(), Error> {
    if tools.len() > MAX_TOOLS_PER_REQUEST {
        return Err(agent_err!(InvalidRequest, "request offers too many tools"));
    }
    let mut names = HashSet::with_capacity(tools.len());
    if tools.iter().all(|tool| names.insert(tool.name())) {
        Ok(())
    } else {
        Err(agent_err!(
            InvalidRequest,
            "request offers a tool name twice"
        ))
    }
}

// Calls of an assistant message stay pending until their results follow it.
fn validate_conversation(messages: &[ChatMessage]) -> Result<(), Error> {
    let mut pending: HashSet<&ProviderCallId> = HashSet::new();
    for message in messages {
        match message {
            ChatMessage::ToolResult { call_id, .. } => {
                if !pending.remove(call_id) {
                    return Err(agent_err!(
                        InvalidRequest,
                        "tool result does not answer a pending call"
                    ));
                }
            }
            ChatMessage::User { text } => {
                ensure_answered(&pending)?;
                if text.is_empty() {
                    return Err(agent_err!(InvalidRequest, "user message is empty"));
                }
            }
            ChatMessage::Assistant {
                blocks, tool_calls, ..
            } => {
                ensure_answered(&pending)?;
                if blocks.is_empty() && tool_calls.is_empty() {
                    return Err(agent_err!(InvalidRequest, "assistant message is empty"));
                }
                for call in tool_calls {
                    if !pending.insert(call.id()) {
                        return Err(agent_err!(InvalidRequest, "tool call id is duplicated"));
                    }
                }
            }
        }
    }
    ensure_answered(&pending)
}

fn ensure_answered(pending: &HashSet<&ProviderCallId>) -> Result<(), Error> {
    if pending.is_empty() {
        Ok(())
    } else {
        Err(agent_err!(InvalidRequest, "tool call has no result"))
    }
}

fn message_bytes(message: &ChatMessage) -> usize {
    match message {
        ChatMessage::User { text } => text.len(),
        ChatMessage::Assistant {
            blocks,
            tool_calls,
            replay,
        } => {
            let blocks = blocks.iter().map(|block| block.text.len());
            let replay = replay.iter().map(|state| state.json().len());
            let calls = tool_calls.iter().map(|call| {
                call.id()
                    .as_str()
                    .len()
                    .saturating_add(call.name().as_str().len())
                    .saturating_add(call.arguments().as_str().len())
            });
            blocks
                .chain(calls)
                .chain(replay)
                .fold(0, usize::saturating_add)
        }
        ChatMessage::ToolResult { call_id, content } => {
            call_id.as_str().len().saturating_add(content.len())
        }
    }
}

fn descriptor_bytes(tool: &ToolDescriptor) -> usize {
    tool.name()
        .as_str()
        .len()
        .saturating_add(tool.description().len())
        .saturating_add(tool.input_schema().len())
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ChatRequest>();
};
