//! The chat-completions request body.
use crate::prelude::*;

use crate::config::{DataCollection, FallbackPolicy, ParameterPolicy, RetentionPolicy};
use agent::{ChatBlock, ReplayFormat, ReplayState};
use json_base::serde_json::value::RawValue;
use money_base::PicoUsd;
use observe_base::tracing::warn;
use serde::Serialize;

const PICO_PER_USD_PER_MTOK: u64 = 1_000_000;

#[derive(Debug, Serialize)]
pub(crate) struct RequestBody<'a> {
    model: &'a str,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    models: &'a [String],
    messages: Vec<Message<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<WireProvider<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<WireReasoning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    stream: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool<'a>>,
}

impl<'a> RequestBody<'a> {
    pub(crate) fn try_new(
        config: &'a OpenRouterConfig,
        request: &'a ChatRequest,
    ) -> Result<Self, Error> {
        Ok(Self {
            model: config.model(),
            models: config.fallback_models(),
            messages: build_messages(request),
            provider: (!config.routing().is_default()).then(|| WireProvider::new(config.routing())),
            reasoning: WireReasoning::new(config.reasoning(), config.reasoning_visibility()),
            // Omitted without a limit: naming the room would exclude providers with a lower maximum.
            max_tokens: config.max_tokens(),
            temperature: config.temperature(),
            stream: true,
            tools: build_tools(request.tools())?,
        })
    }
}

#[derive(Debug, Serialize)]
struct WireReasoning {
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exclude: Option<bool>,
}

impl WireReasoning {
    fn new(reasoning: Reasoning, visibility: ReasoningVisibility) -> Option<Self> {
        let (effort, max_tokens) = match reasoning {
            Reasoning::Default => (None, None),
            Reasoning::Off => (Some("none"), None),
            Reasoning::Effort(effort) => (Some(effort.wire_name()), None),
            Reasoning::Budget(budget) => (None, Some(budget.get())),
        };
        // Excluding the text of disabled reasoning says nothing.
        let exclude = (visibility == ReasoningVisibility::Hidden && reasoning != Reasoning::Off)
            .then_some(true);
        (effort.is_some() || max_tokens.is_some() || exclude.is_some()).then_some(Self {
            effort,
            max_tokens,
            exclude,
        })
    }
}

#[derive(Debug, Serialize)]
struct WireProvider<'a> {
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    order: &'a [String],
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    only: &'a [String],
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    ignore: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    allow_fallbacks: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    require_parameters: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data_collection: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    zdr: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    quantizations: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sort: Option<WireSort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_price: Option<WireMaxPrice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preferred_min_throughput: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preferred_max_latency: Option<Box<RawValue>>,
}

impl<'a> WireProvider<'a> {
    fn new(routing: &'a ProviderRouting) -> Self {
        let parts = routing.parts();
        Self {
            order: &parts.order,
            only: &parts.only,
            ignore: &parts.ignore,
            allow_fallbacks: match parts.allow_fallbacks {
                FallbackPolicy::Default => None,
                FallbackPolicy::Allow => Some(true),
                FallbackPolicy::Deny => Some(false),
            },
            require_parameters: match parts.require_parameters {
                ParameterPolicy::Default => None,
                ParameterPolicy::Require => Some(true),
            },
            data_collection: match parts.data_collection {
                DataCollection::Default => None,
                DataCollection::Allow => Some("allow"),
                DataCollection::Deny => Some("deny"),
            },
            zdr: match parts.zdr {
                RetentionPolicy::Default => None,
                RetentionPolicy::ZeroRetentionOnly => Some(true),
            },
            quantizations: parts.quantizations.iter().map(|q| q.as_str()).collect(),
            sort: parts.sort.map(|sort| WireSort {
                by: sort.by.as_str(),
                partition: sort.partition.as_str(),
            }),
            max_price: parts.max_price.map(|price| WireMaxPrice {
                prompt: price.prompt().map(usd_per_mtok),
                completion: price.completion().map(usd_per_mtok),
            }),
            preferred_min_throughput: parts.preferred_min_throughput,
            preferred_max_latency: parts
                .preferred_max_latency_ms
                .map(|ms| scaled_number(u64::from(ms), 1000, 3)),
        }
    }
}

#[derive(Debug, Serialize)]
struct WireSort {
    by: &'static str,
    partition: &'static str,
}

/// OpenRouter's `max_price`, in USD per million tokens.
#[derive(Debug, Serialize)]
struct WireMaxPrice {
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    completion: Option<Box<RawValue>>,
}

// Picodollars per token times 10^6 tokens is USD per million tokens / 10^6.
fn usd_per_mtok(price: PicoUsd) -> Box<RawValue> {
    scaled_number(price.as_pico(), PICO_PER_USD_PER_MTOK, 6)
}

/// Formats `value / divisor` exactly as a JSON number; `divisor` is `10^digits`.
fn scaled_number(value: u64, divisor: u64, digits: usize) -> Box<RawValue> {
    let whole = value / divisor;
    let fraction = value % divisor;
    let text = if fraction == 0 {
        whole.to_string()
    } else {
        let fraction = format!("{fraction:0digits$}");
        format!("{whole}.{}", fraction.trim_end_matches('0'))
    };
    // Digits and one dot always form a valid JSON number; the null default is unreachable.
    RawValue::from_string(text).unwrap_or_default()
}

#[derive(Debug, Serialize)]
struct Message<'a> {
    role: &'static str,
    content: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<WireToolCall<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_details: Option<Box<RawValue>>,
}

impl Message<'_> {
    fn text(role: &'static str, text: &str) -> Self {
        Self {
            role,
            content: text.to_owned(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            reasoning_details: None,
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
        ChatMessage::Assistant {
            blocks,
            tool_calls,
            replay,
        } => {
            let content = assistant_text(blocks);
            let reasoning_details = replay.as_ref().and_then(replay_details);
            // A round of only thinking text has nothing this API can replay.
            if content.is_empty() && tool_calls.is_empty() && reasoning_details.is_none() {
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
                reasoning_details,
            })
        }
        ChatMessage::ToolResult { call_id, content } => Some(Message {
            role: "tool",
            content: content.clone(),
            tool_calls: Vec::new(),
            tool_call_id: Some(call_id.as_str()),
            reasoning_details: None,
        }),
    }
}

// Another format or a corrupt body is dropped: the round still replays its text and calls.
fn replay_details(state: &ReplayState) -> Option<Box<RawValue>> {
    if state.format() != ReplayFormat::OpenRouterReasoningDetailsV1 {
        return None;
    }
    let is_array = state.json().trim_start().starts_with('[');
    match RawValue::from_string(state.json().to_owned()) {
        Ok(raw) if is_array => Some(raw),
        _ => {
            warn!(
                json_bytes = state.json().len(),
                "dropping replay state that is not a json array"
            );
            None
        }
    }
}

fn assistant_text(blocks: &[ChatBlock]) -> String {
    blocks
        .iter()
        .filter(|block| block.kind == BlockKind::Text)
        .map(|block| block.text.as_str())
        .collect()
}

fn build_tools(tools: &[ToolDescriptor]) -> Result<Vec<WireTool<'_>>, Error> {
    tools
        .iter()
        .map(|tool| {
            let parameters =
                RawValue::from_string(tool.input_schema().to_owned()).map_err(|error| {
                    agent_openrouter_err!(
                        InvalidRequest,
                        "tool input schema is not valid json",
                        error
                    )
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
