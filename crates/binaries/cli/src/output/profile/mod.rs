//! Model profile output.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{OpenRouterView, ProfileView, ReasoningChoice};
use serde_json::{Value, json};

use super::money::cap_per_mtok;

fn codes<T: ToString>(values: &[T]) -> Vec<String> {
    values.iter().map(ToString::to_string).collect()
}

/// `default`, `off`, an effort such as `high`, or `budget`.
fn reasoning_mode(choice: ReasoningChoice) -> String {
    match choice {
        ReasoningChoice::Default => String::from("default"),
        ReasoningChoice::Off => String::from("off"),
        ReasoningChoice::Effort(level) => level.to_string(),
        ReasoningChoice::Budget(_) => String::from("budget"),
        ReasoningChoice::Unknown(code) => format!("unknown ({code})"),
        _ => String::from("unknown"),
    }
}

fn openrouter(settings: &OpenRouterView) -> Value {
    let code = |code: Option<String>| code.map_or(Value::Null, Value::from);
    json!({
        "fallback_models": settings.fallback_models,
        "order": settings.order,
        "only": settings.only,
        "ignore": settings.ignore,
        "allow_fallbacks": code(settings.allow_fallbacks.map(|code| code.to_string())),
        "require_parameters": code(settings.require_parameters.map(|code| code.to_string())),
        "data_collection": code(settings.data_collection.map(|code| code.to_string())),
        "zdr": code(settings.zdr.map(|code| code.to_string())),
        "quantizations": codes(&settings.quantizations),
        "sort": code(settings.sort.map(|code| code.to_string())),
        "sort_partition": code(settings.sort_partition.map(|code| code.to_string())),
        "max_prompt_usd_per_mtok": cap_per_mtok(settings.max_prompt_price),
        "max_completion_usd_per_mtok": cap_per_mtok(settings.max_completion_price),
        "min_throughput_tps": settings.min_throughput_tps,
        "max_latency_ms": settings.max_latency_ms,
    })
}

pub(crate) fn profile(profile: &ProfileView) -> Value {
    let params = &profile.params;
    let budget = match params.reasoning {
        ReasoningChoice::Budget(tokens) => Some(tokens),
        _ => None,
    };
    json!({
        "id": profile.id.id().to_string(),
        "name": profile.name,
        "provider_kind": profile.provider.kind().to_string(),
        "model": profile.model,
        "base_url": profile.base_url,
        "context_window_tokens": params.context_window_tokens,
        "max_output_tokens": params.max_output_tokens,
        "temperature_milli": params.temperature_milli,
        "reasoning": reasoning_mode(params.reasoning),
        "reasoning_budget_tokens": budget,
        "reasoning_visibility": params.reasoning_visibility.to_string(),
        "openrouter": profile.provider.openrouter().map(openrouter),
        "has_secret": profile.has_secret,
        "revision": profile.revision,
    })
}

/// `id  name  kind/model  (key set)`, plus fallbacks of an OpenRouter profile.
pub(crate) fn profile_text(profile: &ProfileView) -> String {
    let key = if profile.has_secret {
        "key set"
    } else {
        "no key"
    };
    let fallbacks = profile
        .provider
        .openrouter()
        .filter(|settings| !settings.fallback_models.is_empty())
        .map(|settings| format!("  fallbacks {}", settings.fallback_models.join(",")))
        .unwrap_or_default();
    format!(
        "{}  {}  {}/{}  ({key}){fallbacks}",
        profile.id.id(),
        profile.name,
        profile.provider.kind(),
        profile.model
    )
}
