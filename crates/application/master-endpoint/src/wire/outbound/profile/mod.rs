//! Model profiles to wire `ProfileInfo`.
use crate::prelude::*;

use catalog::{
    ContextWindow, DataCollection, FallbackPolicy, ModelProfile, ModelServer, OpenRouterSettings,
    ParameterPolicy, ProfileParams, ProviderKind, Quantization, QueueOrder, ReasoningConfig,
    ReasoningEffort, ReasoningVisibility, RetentionPolicy, SortBy, SortPartition, WindowSource,
};
use protocol::{
    ContextWindowW, DataCollectionCode, FallbackPolicyCode, HasSecret, ModelServerSettingsW,
    ModelServerW, OpenRouterSettingsW, ParameterPolicyCode, ProfileInfo, ProfileParamsW,
    ProviderKindCode, ProviderKindW, QuantizationCode, QueueOrderCode, ReasoningLevel,
    ReasoningModeCode, ReasoningVisibilityCode, ReasoningW, RetentionCode, SortByCode,
    SortPartitionCode, WindowSourceCode,
};

use super::{actor, millis};

/// The `MasterInfo` entry of `kind` with its display label.
pub(crate) fn provider_kind_info(kind: ProviderKind) -> ProviderKindW {
    let label = match kind {
        ProviderKind::OpenAi => "OpenAI-compatible",
        ProviderKind::OpenRouter => "OpenRouter",
    };
    ProviderKindW {
        kind: provider_kind(kind),
        label: label.to_owned(),
    }
}

const fn provider_kind(kind: ProviderKind) -> ProviderKindCode {
    match kind {
        ProviderKind::OpenAi => ProviderKindCode::OPENAI,
        ProviderKind::OpenRouter => ProviderKindCode::OPENROUTER,
    }
}

pub(crate) fn profile_info(profile: &ModelProfile, used_by_sessions: u32) -> ProfileInfo {
    let parts = profile.parts();
    ProfileInfo {
        profile_id: parts.profile_id,
        name: parts.name.as_str().to_owned(),
        provider_kind: provider_kind(parts.provider.kind()),
        model: parts.model.as_str().to_owned(),
        base_url: parts.base_url.as_ref().map(|url| url.as_str().to_owned()),
        server: profile.server().clone(),
        params: params(&parts.params),
        openrouter: parts.provider.openrouter().map(openrouter),
        has_secret: if profile.has_secret() {
            HasSecret::Yes
        } else {
            HasSecret::No
        },
        used_by_sessions,
        revision: profile_revision(parts.revision),
        updated_by: actor(parts.updated_by),
        updated_at_ms: millis(parts.updated_at),
        ext: Vec::new(),
    }
}

pub(crate) fn model_server(server: ModelServer) -> ModelServerW {
    let settings = server.settings;
    ModelServerW {
        address: server.address,
        settings: ModelServerSettingsW {
            requests_at_once: settings.requests_at_once.map(|requests| requests.get()),
            order: match settings.order {
                QueueOrder::ToEnd => QueueOrderCode::TO_END,
                QueueOrder::TakeTurns => QueueOrderCode::TAKE_TURNS,
            },
            first_token_secs: settings.first_token.get(),
        },
    }
}

pub(crate) fn profile_revision(revision: catalog::Revision) -> u32 {
    u32::try_from(revision.get()).unwrap_or(u32::MAX)
}

fn params(params: &ProfileParams) -> ProfileParamsW {
    let (mode, effort, budget_tokens) = match params.reasoning {
        ReasoningConfig::Default => (ReasoningModeCode::DEFAULT, None, None),
        ReasoningConfig::Off => (ReasoningModeCode::OFF, None, None),
        ReasoningConfig::Effort(effort) => (
            ReasoningModeCode::EFFORT,
            Some(reasoning_level(effort)),
            None,
        ),
        ReasoningConfig::Budget(tokens) => (ReasoningModeCode::BUDGET, None, Some(tokens.get())),
    };
    ProfileParamsW {
        context_window: params.context_window.map(context_window),
        max_output_tokens: params.max_output_tokens.map(|tokens| tokens.get()),
        temperature_milli: params.temperature_milli.map(|milli| milli.get()),
        reasoning: ReasoningW {
            mode,
            effort,
            budget_tokens,
            visibility: match params.reasoning_visibility {
                ReasoningVisibility::Shown => ReasoningVisibilityCode::SHOWN,
                ReasoningVisibility::Hidden => ReasoningVisibilityCode::HIDDEN,
            },
        },
    }
}

const fn context_window(window: ContextWindow) -> ContextWindowW {
    ContextWindowW {
        tokens: window.tokens.get(),
        source: match window.source {
            WindowSource::User => WindowSourceCode::USER,
            WindowSource::Catalogue => WindowSourceCode::CATALOGUE,
            WindowSource::Server => WindowSourceCode::SERVER,
        },
    }
}

const fn reasoning_level(effort: ReasoningEffort) -> ReasoningLevel {
    match effort {
        ReasoningEffort::Minimal => ReasoningLevel::MINIMAL,
        ReasoningEffort::Low => ReasoningLevel::LOW,
        ReasoningEffort::Medium => ReasoningLevel::MEDIUM,
        ReasoningEffort::High => ReasoningLevel::HIGH,
        ReasoningEffort::XHigh => ReasoningLevel::XHIGH,
        ReasoningEffort::Max => ReasoningLevel::MAX,
    }
}

fn openrouter(settings: &OpenRouterSettings) -> OpenRouterSettingsW {
    let routing = settings.routing().parts();
    let slugs = |slugs: &[catalog::ProviderSlug]| {
        slugs
            .iter()
            .map(|slug| slug.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    OpenRouterSettingsW {
        fallback_models: settings
            .fallback_models()
            .as_slice()
            .iter()
            .map(|model| model.as_str().to_owned())
            .collect(),
        order: slugs(&routing.order),
        only: slugs(&routing.only),
        ignore: slugs(&routing.ignore),
        allow_fallbacks: match routing.allow_fallbacks {
            FallbackPolicy::Default => None,
            FallbackPolicy::Allow => Some(FallbackPolicyCode::ALLOW),
            FallbackPolicy::Deny => Some(FallbackPolicyCode::DENY),
        },
        require_parameters: match routing.require_parameters {
            ParameterPolicy::Default => None,
            ParameterPolicy::Require => Some(ParameterPolicyCode::REQUIRE),
        },
        data_collection: match routing.data_collection {
            DataCollection::Default => None,
            DataCollection::Allow => Some(DataCollectionCode::ALLOW),
            DataCollection::Deny => Some(DataCollectionCode::DENY),
        },
        zdr: match routing.zdr {
            RetentionPolicy::Default => None,
            RetentionPolicy::ZeroRetentionOnly => Some(RetentionCode::ZERO_RETENTION_ONLY),
        },
        quantizations: routing
            .quantizations
            .iter()
            .map(|quantization| quantization_code(*quantization))
            .collect(),
        sort: routing.sort.map(|sort| match sort.by {
            SortBy::Price => SortByCode::PRICE,
            SortBy::Throughput => SortByCode::THROUGHPUT,
            SortBy::Latency => SortByCode::LATENCY,
        }),
        sort_partition: routing.sort.map(|sort| match sort.partition {
            SortPartition::Model => SortPartitionCode::MODEL,
            SortPartition::None => SortPartitionCode::NONE,
        }),
        max_prompt_pico_usd: routing
            .max_price
            .and_then(|price| price.prompt())
            .map(|price| price.as_pico()),
        max_completion_pico_usd: routing
            .max_price
            .and_then(|price| price.completion())
            .map(|price| price.as_pico()),
        min_throughput_tps: routing.preferred_min_throughput.map(|tps| tps.get()),
        max_latency_ms: routing.preferred_max_latency.map(|ms| ms.get()),
        ext: Vec::new(),
    }
}

const fn quantization_code(quantization: Quantization) -> QuantizationCode {
    match quantization {
        Quantization::Int4 => QuantizationCode::INT4,
        Quantization::Int8 => QuantizationCode::INT8,
        Quantization::Fp4 => QuantizationCode::FP4,
        Quantization::Fp6 => QuantizationCode::FP6,
        Quantization::Fp8 => QuantizationCode::FP8,
        Quantization::Fp16 => QuantizationCode::FP16,
        Quantization::Bf16 => QuantizationCode::BF16,
        Quantization::Fp32 => QuantizationCode::FP32,
        Quantization::Unknown => QuantizationCode::UNKNOWN,
    }
}
