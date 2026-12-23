//! Chat-completions wire types. Serde stays here, away from `agent` types.
use crate::prelude::*;

use agent::ChatBlock;
use json_base::serde_json::{Value, value::RawValue};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub(crate) struct RequestBody<'a> {
    model: &'a str,
    messages: Vec<Message<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    stream: bool,
    stream_options: StreamOptions,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool<'a>>,
}

impl<'a> RequestBody<'a> {
    pub(crate) fn try_new(
        config: &'a OpenAiConfig,
        request: &'a ChatRequest,
    ) -> Result<Self, Error> {
        Ok(Self {
            model: config.model(),
            messages: build_messages(request),
            max_tokens: config.request_max_tokens(request),
            temperature: config.temperature(),
            reasoning_effort: config.reasoning_effort().map(ReasoningEffort::wire_name),
            stream: true,
            stream_options: StreamOptions {
                include_usage: true,
            },
            tools: build_tools(request.tools())?,
        })
    }
}

#[derive(Debug, Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Debug, Serialize)]
struct Message<'a> {
    role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<WireToolCall<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<&'a str>,
}

impl Message<'_> {
    fn text(role: &'static str, text: &str) -> Self {
        Self {
            role,
            content: Some(text.to_owned()),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }
}

#[derive(Debug, Serialize)]
struct WireToolCall<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunctionCall<'a>,
}

#[derive(Debug, Serialize)]
struct WireFunctionCall<'a> {
    name: &'a str,
    arguments: &'a str,
}

#[derive(Debug, Serialize)]
struct WireTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunction<'a>,
}

#[derive(Debug, Serialize)]
struct WireFunction<'a> {
    name: &'a str,
    description: &'a str,
    parameters: Box<RawValue>,
}

fn build_messages(request: &ChatRequest) -> Vec<Message<'_>> {
    let system = request
        .system()
        .map(|text| Message::text("system", text))
        .into_iter();
    let conversation = request.messages().iter().filter_map(build_message);
    system.chain(conversation).collect()
}

fn build_message(message: &ChatMessage) -> Option<Message<'_>> {
    match message {
        ChatMessage::User { text } => Some(Message::text("user", text)),
        // This API has no replay state; state from another provider is dropped.
        ChatMessage::Assistant {
            blocks,
            tool_calls,
            replay: _,
        } => {
            let content = assistant_text(blocks);
            // A round of only thinking has nothing this API can replay.
            if content.is_none() && tool_calls.is_empty() {
                return None;
            }
            Some(Message {
                role: "assistant",
                content,
                tool_calls: tool_calls
                    .iter()
                    .map(|call| WireToolCall {
                        id: call.id().as_str(),
                        kind: "function",
                        function: WireFunctionCall {
                            name: call.name().as_str(),
                            arguments: call.arguments().as_str(),
                        },
                    })
                    .collect(),
                tool_call_id: None,
            })
        }
        ChatMessage::ToolResult { call_id, content } => Some(Message {
            role: "tool",
            content: Some(content.clone()),
            tool_calls: Vec::new(),
            tool_call_id: Some(call_id.as_str()),
        }),
    }
}

fn assistant_text(blocks: &[ChatBlock]) -> Option<String> {
    let text: String = blocks
        .iter()
        .filter(|block| block.kind == BlockKind::Text)
        .map(|block| block.text.as_str())
        .collect();
    (!text.is_empty()).then_some(text)
}

fn build_tools(tools: &[ToolDescriptor]) -> Result<Vec<WireTool<'_>>, Error> {
    tools
        .iter()
        .map(|tool| {
            let parameters =
                RawValue::from_string(tool.input_schema().to_owned()).map_err(|error| {
                    agent_openai_err!(InvalidRequest, "tool input schema is not valid json", error)
                })?;
            Ok(WireTool {
                kind: "function",
                function: WireFunction {
                    name: tool.name().as_str(),
                    description: tool.description(),
                    parameters,
                },
            })
        })
        .collect()
}

#[derive(Debug, Deserialize)]
pub(crate) struct StreamChunk {
    pub(crate) model: Option<String>,
    pub(crate) choices: Option<Vec<StreamChoice>>,
    pub(crate) usage: Option<WireUsage>,
    pub(crate) error: Option<WireError>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StreamChoice {
    pub(crate) delta: Option<StreamDelta>,
    pub(crate) finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StreamDelta {
    pub(crate) content: Option<String>,
    pub(crate) refusal: Option<String>,
    pub(crate) reasoning_content: Option<String>,
    pub(crate) reasoning: Option<String>,
    pub(crate) tool_calls: Option<Vec<WireToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct WireToolCallDelta {
    #[serde(default)]
    pub(crate) index: u32,
    pub(crate) id: Option<String>,
    pub(crate) function: Option<WireFunctionDelta>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct WireFunctionDelta {
    pub(crate) name: Option<String>,
    pub(crate) arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct WireUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    prompt_tokens_details: Option<PromptDetails>,
    completion_tokens_details: Option<CompletionDetails>,
}

#[derive(Debug, Deserialize)]
struct PromptDetails {
    #[serde(default)]
    cached_tokens: u64,
    #[serde(default)]
    cache_write_tokens: u64,
}

#[derive(Debug, Deserialize)]
struct CompletionDetails {
    #[serde(default)]
    reasoning_tokens: u64,
}

impl From<WireUsage> for TokenUsage {
    fn from(usage: WireUsage) -> Self {
        let prompt = usage.prompt_tokens_details.as_ref();
        Self {
            input: usage.prompt_tokens,
            output: usage.completion_tokens,
            reasoning: usage
                .completion_tokens_details
                .map_or(0, |details| details.reasoning_tokens),
            cache_read: prompt.map_or(0, |details| details.cached_tokens),
            cache_write: prompt.map_or(0, |details| details.cache_write_tokens),
            cost: None,
            upstream_cost: None,
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct ErrorEnvelope {
    pub(crate) error: Option<WireError>,
}

/// A provider's error object. Its text is untrusted and kept only as a quoted detail.
#[derive(Debug, Deserialize)]
pub(crate) struct WireError {
    pub(crate) code: Option<Value>,
    #[serde(rename = "type")]
    pub(crate) kind: Option<String>,
    pub(crate) message: Option<String>,
}
