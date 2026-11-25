//! Stream chunks and error bodies. Provider text is inspected, never kept in errors.
use crate::prelude::*;

use json_base::serde_json::{Value, value::RawValue};
use money_base::PicoUsd;
use observe_base::tracing::warn;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(crate) struct StreamChunk {
    pub(crate) model: Option<String>,
    pub(crate) provider: Option<String>,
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
    pub(crate) reasoning: Option<String>,
    pub(crate) reasoning_details: Option<Vec<Value>>,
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
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    prompt_tokens_details: Option<PromptDetails>,
    completion_tokens_details: Option<CompletionDetails>,
    cost: Option<Box<RawValue>>,
    cost_details: Option<CostDetails>,
}

#[derive(Debug, Deserialize)]
struct PromptDetails {
    cached_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct CompletionDetails {
    reasoning_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct CostDetails {
    upstream_inference_cost: Option<Box<RawValue>>,
}

impl From<WireUsage> for TokenUsage {
    fn from(usage: WireUsage) -> Self {
        let prompt = usage.prompt_tokens_details.as_ref();
        Self {
            input: usage.prompt_tokens.unwrap_or(0),
            output: usage.completion_tokens.unwrap_or(0),
            reasoning: usage
                .completion_tokens_details
                .and_then(|details| details.reasoning_tokens)
                .unwrap_or(0),
            cache_read: prompt
                .and_then(|details| details.cached_tokens)
                .unwrap_or(0),
            cache_write: prompt
                .and_then(|details| details.cache_write_tokens)
                .unwrap_or(0),
            cost: usage.cost.as_deref().and_then(amount),
            upstream_cost: usage
                .cost_details
                .and_then(|details| details.upstream_inference_cost)
                .as_deref()
                .and_then(amount),
        }
    }
}

// Accounting is best effort: an unreadable cost is unknown, not a failed round.
fn amount(raw: &RawValue) -> Option<PicoUsd> {
    let text = raw.get().trim();
    if text == "null" {
        return None;
    }
    match PicoUsd::parse_decimal(text) {
        Ok(amount) => Some(amount),
        Err(error) => {
            warn!(kind = ?error.kind(), "provider cost is not a usd amount");
            None
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct ErrorEnvelope {
    pub(crate) error: Option<WireError>,
}

/// OpenRouter's error object.
#[derive(Debug, Deserialize)]
pub(crate) struct WireError {
    pub(crate) code: Option<Value>,
    pub(crate) message: Option<String>,
    pub(crate) metadata: Option<Value>,
}
