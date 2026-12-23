//! Profile settings and catalogue queries to client DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{
    BaseUrlChoice, ContextWindowW, DataCollectionCode, FallbackPolicyCode, ListLocalModels,
    ListModels, ModelParamCode, OpenRouterSettingsW, PageToken, ParameterPolicyCode,
    ProfileParamsW, ProviderKindCode, QuantizationCode, ReasoningLevel, ReasoningModeCode,
    ReasoningVisibilityCode, ReasoningW, RefreshCatalog, RetentionCode, SortByCode,
    SortPartitionCode, WindowSourceCode, WireBytes,
};

use crate::view::{
    BaseUrlChange, CatalogRefresh, ModelsQuery, OpenRouterView, ProfileParams, ProviderKind,
    ProviderView, ReasoningChoice,
};

pub(super) fn wire_kind(kind: ProviderKind) -> ProviderKindCode {
    ProviderKindCode::new(kind.code())
}

/// The kind code and, for OpenRouter, its settings.
pub(super) fn wire_provider(
    provider: &ProviderView,
) -> (ProviderKindCode, Option<OpenRouterSettingsW>) {
    (
        wire_kind(provider.kind()),
        provider.openrouter().map(wire_openrouter),
    )
}

fn wire_reasoning(params: &ProfileParams) -> ReasoningW {
    let (mode, effort, budget_tokens) = match params.reasoning {
        ReasoningChoice::Default => (ReasoningModeCode::DEFAULT, None, None),
        ReasoningChoice::Off => (ReasoningModeCode::OFF, None, None),
        ReasoningChoice::Effort(level) => (
            ReasoningModeCode::EFFORT,
            Some(ReasoningLevel::new(level.code())),
            None,
        ),
        ReasoningChoice::Budget(tokens) => (ReasoningModeCode::BUDGET, None, Some(tokens)),
        ReasoningChoice::Unknown(code) => (ReasoningModeCode::new(code), None, None),
    };
    ReasoningW {
        mode,
        effort,
        budget_tokens,
        visibility: ReasoningVisibilityCode::new(params.reasoning_visibility.code()),
    }
}

pub(super) fn wire_params(params: &ProfileParams) -> ProfileParamsW {
    ProfileParamsW {
        context_window: params.context_window.map(|window| ContextWindowW {
            tokens: window.tokens,
            source: WindowSourceCode::new(window.source.code()),
        }),
        max_output_tokens: params.max_output_tokens,
        temperature_milli: params.temperature_milli,
        reasoning: wire_reasoning(params),
    }
}

pub(super) fn wire_openrouter(settings: &OpenRouterView) -> OpenRouterSettingsW {
    OpenRouterSettingsW {
        fallback_models: settings.fallback_models.clone(),
        order: settings.order.clone(),
        only: settings.only.clone(),
        ignore: settings.ignore.clone(),
        allow_fallbacks: settings
            .allow_fallbacks
            .map(|policy| FallbackPolicyCode::new(policy.code())),
        require_parameters: settings
            .require_parameters
            .map(|policy| ParameterPolicyCode::new(policy.code())),
        data_collection: settings
            .data_collection
            .map(|policy| DataCollectionCode::new(policy.code())),
        zdr: settings.zdr.map(|zdr| RetentionCode::new(zdr.code())),
        quantizations: settings
            .quantizations
            .iter()
            .map(|quantization| QuantizationCode::new(quantization.code()))
            .collect(),
        sort: settings.sort.map(|sort| SortByCode::new(sort.code())),
        sort_partition: settings
            .sort_partition
            .map(|partition| SortPartitionCode::new(partition.code())),
        max_prompt_pico_usd: settings.max_prompt_price.map(|price| price.pico()),
        max_completion_pico_usd: settings.max_completion_price.map(|price| price.pico()),
        min_throughput_tps: settings.min_throughput_tps,
        max_latency_ms: settings.max_latency_ms,
        ext: Vec::new(),
    }
}

pub(super) fn wire_base_url(change: &BaseUrlChange) -> BaseUrlChoice {
    match change {
        BaseUrlChange::Keep => BaseUrlChoice::Keep,
        BaseUrlChange::Set(url) => BaseUrlChoice::Set(url.clone()),
        BaseUrlChange::Clear => BaseUrlChoice::Clear,
    }
}

pub(super) fn list_models(query: ModelsQuery) -> ListModels {
    ListModels {
        provider_kind: wire_kind(query.provider),
        query: query.text,
        require: query
            .require
            .into_iter()
            .map(|param| ModelParamCode::new(param.code()))
            .collect(),
        refresh: match query.refresh {
            CatalogRefresh::Cached => RefreshCatalog::CACHED,
            CatalogRefresh::Refresh => RefreshCatalog::REFRESH,
        },
        after: query
            .after
            .map(|cursor| PageToken::new(WireBytes::new(cursor.0))),
        limit: query.limit,
    }
}

pub(super) const fn list_local_models(profile_id: id_base::ProfileId) -> ListLocalModels {
    ListLocalModels { profile_id }
}
