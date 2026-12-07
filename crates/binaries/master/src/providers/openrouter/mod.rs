//! OpenRouter profiles as `hn-code-agent-openrouter` settings; the domain routing
//! vocabulary maps one to one onto the adapter's.
use crate::prelude::*;

use std::num::NonZeroU32;

use agent_openrouter::{
    DataCollection, FallbackPolicy, MaxPrice, OpenRouterConfig, ParameterPolicy, ProviderRouting,
    ProviderRoutingParts, Quantization, Reasoning, ReasoningEffort, ReasoningVisibility,
    RetentionPolicy, RoutingSort, SortBy, SortPartition,
};
use catalog::{
    DataCollection as ProfileDataCollection, FallbackPolicy as ProfileFallbackPolicy, ModelProfile,
    OpenRouterSettings, ParameterPolicy as ProfileParameterPolicy,
    ProviderRouting as ProfileRouting, ProviderSlug, Quantization as ProfileQuantization,
    ReasoningConfig, ReasoningEffort as ProfileEffort, ReasoningVisibility as ProfileVisibility,
    RetentionPolicy as ProfileRetention, SortBy as ProfileSortBy,
    SortPartition as ProfileSortPartition,
};

/// Maps an OpenRouter profile, its settings and its key to adapter settings.
///
/// # Errors
///
/// `Config` when the adapter refuses a value; the profile is then unusable.
pub(crate) fn openrouter_config(
    profile: &ModelProfile,
    settings: &OpenRouterSettings,
    key: &str,
) -> Result<OpenRouterConfig, Error> {
    let parts = profile.parts();
    let mut config = OpenRouterConfig::try_new(key, parts.model.as_str()).map_err(refused)?;
    if let Some(base_url) = &parts.base_url {
        config = config.with_base_url(base_url.as_str()).map_err(refused)?;
    }
    let fallbacks = settings
        .fallback_models()
        .as_slice()
        .iter()
        .map(|model| model.as_str());
    config = config
        .with_fallback_models(fallbacks)
        .map_err(refused)?
        .with_routing(routing(settings.routing())?)
        .with_reasoning(reasoning(parts.params.reasoning)?)
        .with_reasoning_visibility(match parts.params.reasoning_visibility {
            ProfileVisibility::Shown => ReasoningVisibility::Shown,
            ProfileVisibility::Hidden => ReasoningVisibility::Hidden,
        });
    if let Some(tokens) = parts.params.max_output_tokens {
        config = config.with_max_tokens(tokens.get()).map_err(refused)?;
    }
    if let Some(milli) = parts.params.temperature_milli {
        config = config
            .with_temperature(f32::from(milli.get()) / 1000.0)
            .map_err(refused)?;
    }
    Ok(config)
}

fn routing(routing: &ProfileRouting) -> Result<ProviderRouting, Error> {
    let parts = routing.parts();
    let slugs =
        |slugs: &[ProviderSlug]| slugs.iter().map(|slug| slug.as_str().to_owned()).collect();
    let max_price = parts
        .max_price
        .map(|price| MaxPrice::try_new(price.prompt(), price.completion()))
        .transpose()
        .map_err(refused)?;
    ProviderRouting::try_new(ProviderRoutingParts {
        order: slugs(&parts.order),
        only: slugs(&parts.only),
        ignore: slugs(&parts.ignore),
        allow_fallbacks: match parts.allow_fallbacks {
            ProfileFallbackPolicy::Default => FallbackPolicy::Default,
            ProfileFallbackPolicy::Allow => FallbackPolicy::Allow,
            ProfileFallbackPolicy::Deny => FallbackPolicy::Deny,
        },
        require_parameters: match parts.require_parameters {
            ProfileParameterPolicy::Default => ParameterPolicy::Default,
            ProfileParameterPolicy::Require => ParameterPolicy::Require,
        },
        data_collection: match parts.data_collection {
            ProfileDataCollection::Default => DataCollection::Default,
            ProfileDataCollection::Allow => DataCollection::Allow,
            ProfileDataCollection::Deny => DataCollection::Deny,
        },
        zdr: match parts.zdr {
            ProfileRetention::Default => RetentionPolicy::Default,
            ProfileRetention::ZeroRetentionOnly => RetentionPolicy::ZeroRetentionOnly,
        },
        quantizations: parts
            .quantizations
            .iter()
            .map(|&value| quantization(value))
            .collect(),
        sort: parts.sort.map(|sort| RoutingSort {
            by: match sort.by {
                ProfileSortBy::Price => SortBy::Price,
                ProfileSortBy::Throughput => SortBy::Throughput,
                ProfileSortBy::Latency => SortBy::Latency,
            },
            partition: match sort.partition {
                ProfileSortPartition::Model => SortPartition::Model,
                ProfileSortPartition::None => SortPartition::None,
            },
        }),
        max_price,
        preferred_min_throughput: parts.preferred_min_throughput.map(|value| value.get()),
        preferred_max_latency_ms: parts.preferred_max_latency.map(|value| value.get()),
    })
    .map_err(refused)
}

const fn quantization(value: ProfileQuantization) -> Quantization {
    match value {
        ProfileQuantization::Int4 => Quantization::Int4,
        ProfileQuantization::Int8 => Quantization::Int8,
        ProfileQuantization::Fp4 => Quantization::Fp4,
        ProfileQuantization::Fp6 => Quantization::Fp6,
        ProfileQuantization::Fp8 => Quantization::Fp8,
        ProfileQuantization::Fp16 => Quantization::Fp16,
        ProfileQuantization::Bf16 => Quantization::Bf16,
        ProfileQuantization::Fp32 => Quantization::Fp32,
        ProfileQuantization::Unknown => Quantization::Unknown,
    }
}

fn reasoning(config: ReasoningConfig) -> Result<Reasoning, Error> {
    Ok(match config {
        ReasoningConfig::Default => Reasoning::Default,
        ReasoningConfig::Off => Reasoning::Off,
        ReasoningConfig::Effort(effort) => Reasoning::Effort(match effort {
            ProfileEffort::Minimal => ReasoningEffort::Minimal,
            ProfileEffort::Low => ReasoningEffort::Low,
            ProfileEffort::Medium => ReasoningEffort::Medium,
            ProfileEffort::High => ReasoningEffort::High,
            ProfileEffort::XHigh => ReasoningEffort::XHigh,
            ProfileEffort::Max => ReasoningEffort::Max,
        }),
        ReasoningConfig::Budget(tokens) => Reasoning::Budget(
            NonZeroU32::new(tokens.get())
                .ok_or_else(|| master_err!(Config, "reasoning budget is zero"))?,
        ),
    })
}

fn refused(error: agent_openrouter::Error) -> Error {
    master_err!(Config, "openrouter adapter refused the profile", error)
}
