//! Model profile output.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{OpenRouterView, ProfileView, ReasoningChoice};
use serde_json::{Value, json};

use super::money::cap_per_mtok;

/// `default`, `off`, an effort such as `high`, or `budget`.
fn reasoning_mode(choice: ReasoningChoice) -> String {
    match choice {
        ReasoningChoice::Default => String::from("default"),
        ReasoningChoice::Off => String::from("off"),
        ReasoningChoice::Effort(level) => level.wire_name().to_owned(),
        ReasoningChoice::Budget(_) => String::from("budget"),
        ReasoningChoice::Unknown(code) => format!("unknown ({code})"),
    }
}

fn openrouter(settings: &OpenRouterView) -> Value {
    let code = |code: Option<&str>| code.map_or(Value::Null, Value::from);
    json!({
        "fallback_models": settings.fallback_models,
        "order": settings.order,
        "only": settings.only,
        "ignore": settings.ignore,
        "allow_fallbacks": code(settings.allow_fallbacks.map(|code| code.wire_name())),
        "require_parameters": code(settings.require_parameters.map(|code| code.wire_name())),
        "data_collection": code(settings.data_collection.map(|code| code.wire_name())),
        "zdr": code(settings.zdr.map(|code| code.wire_name())),
        "quantizations": settings.quantizations.iter().map(|code| code.wire_name()).collect::<Vec<_>>(),
        "sort": code(settings.sort.map(|code| code.wire_name())),
        "sort_partition": code(settings.sort_partition.map(|code| code.wire_name())),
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
        ReasoningChoice::Default
        | ReasoningChoice::Off
        | ReasoningChoice::Effort(_)
        | ReasoningChoice::Unknown(_) => None,
    };
    json!({
        "id": profile.id.id().to_string(),
        "name": profile.name,
        "provider_kind": profile.provider.kind().wire_name(),
        "model": profile.model,
        "base_url": profile.base_url,
        "server": profile.server.as_str(),
        "context_window_tokens": params.context_window.map(|window| window.tokens),
        "context_window_source": params.context_window.map(|window| window.source.wire_name()),
        "max_output_tokens": params.max_output_tokens,
        "temperature_milli": params.temperature_milli,
        "reasoning": reasoning_mode(params.reasoning),
        "reasoning_budget_tokens": budget,
        "reasoning_visibility": params.reasoning_visibility.wire_name(),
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
        "{}  {}/{}  ({key}){fallbacks}",
        client_present::profile_name(&profile.name),
        client_present::provider_kind(profile.provider.kind()).headline,
        profile.model
    )
}
