//! Profile and model-catalogue DTOs to view types.
use crate::prelude::*;

use id_base::MasterId;
use protocol::{
    HasSecret, LocalModels, ModelInfoW, ModelPage, ModelServerW, OpenRouterSettingsW, PriceKind,
    PriceW, ProfileInfo, ProfileParamsW, ProviderKindCode, ReasoningModeCode, ReasoningSupportW,
    ReasoningW,
};

use crate::error::timestamp;
use crate::view::{
    CatalogFreshness, CivilDate, ContextWindow, CostView, DataCollection, FallbackPolicy,
    LocalModelListStatus, LocalModelView, LocalModelsView, Modality, ModelPageView, ModelParam,
    ModelPricingView, ModelServerSettings, ModelServerView, ModelView, OpenRouterView, PageCursor,
    PageReset, ParameterPolicy, PriceView, ProfileParams, ProfileView, ProviderView, Quantization,
    QueueOrder, ReasoningBudgetSupport, ReasoningChoice, ReasoningLevel, ReasoningRequirement,
    ReasoningSupportView, ReasoningVisibility, Retention, SortBy, SortPartition, WindowSource,
};

/// A known mode missing its effort or budget is malformed; an unknown mode is kept.
fn reasoning(reasoning: ReasoningW) -> Result<ReasoningChoice, Error> {
    let malformed = || {
        client_state_err!(
            Invalid { field: "reasoning" },
            "profile reasoning is malformed"
        )
    };
    Ok(match reasoning.mode {
        ReasoningModeCode::DEFAULT => ReasoningChoice::Default,
        ReasoningModeCode::OFF => ReasoningChoice::Off,
        ReasoningModeCode::EFFORT => ReasoningChoice::Effort(ReasoningLevel::from_code(
            reasoning.effort.ok_or_else(malformed)?.get(),
        )),
        ReasoningModeCode::BUDGET => {
            ReasoningChoice::Budget(reasoning.budget_tokens.ok_or_else(malformed)?)
        }
        other => ReasoningChoice::Unknown(other.get()),
    })
}

fn params(params: ProfileParamsW) -> Result<ProfileParams, Error> {
    Ok(ProfileParams {
        context_window: params.context_window.map(|window| ContextWindow {
            tokens: window.tokens,
            source: WindowSource::from_code(window.source.get()),
        }),
        max_output_tokens: params.max_output_tokens,
        temperature_milli: params.temperature_milli,
        reasoning_visibility: ReasoningVisibility::from_code(params.reasoning.visibility.get()),
        reasoning: reasoning(params.reasoning)?,
    })
}

fn openrouter(settings: OpenRouterSettingsW) -> OpenRouterView {
    OpenRouterView {
        fallback_models: settings.fallback_models,
        order: settings.order,
        only: settings.only,
        ignore: settings.ignore,
        allow_fallbacks: settings
            .allow_fallbacks
            .map(|code| FallbackPolicy::from_code(code.get())),
        require_parameters: settings
            .require_parameters
            .map(|code| ParameterPolicy::from_code(code.get())),
        data_collection: settings
            .data_collection
            .map(|code| DataCollection::from_code(code.get())),
        zdr: settings.zdr.map(|code| Retention::from_code(code.get())),
        quantizations: settings
            .quantizations
            .into_iter()
            .map(|code| Quantization::from_code(code.get()))
            .collect(),
        sort: settings.sort.map(|code| SortBy::from_code(code.get())),
        sort_partition: settings
            .sort_partition
            .map(|code| SortPartition::from_code(code.get())),
        max_prompt_price: settings.max_prompt_pico_usd.map(CostView::from_pico),
        max_completion_price: settings.max_completion_pico_usd.map(CostView::from_pico),
        min_throughput_tps: settings.min_throughput_tps,
        max_latency_ms: settings.max_latency_ms,
    }
}

/// Settings must be present iff the kind is OpenRouter.
fn provider(
    kind: ProviderKindCode,
    settings: Option<OpenRouterSettingsW>,
) -> Result<ProviderView, Error> {
    match (kind, settings) {
        (ProviderKindCode::OPENAI, None) => Ok(ProviderView::OpenAi),
        (ProviderKindCode::OPENROUTER, Some(settings)) => {
            Ok(ProviderView::OpenRouter(Box::new(openrouter(settings))))
        }
        (ProviderKindCode::OPENAI | ProviderKindCode::OPENROUTER, _) | (_, Some(_)) => {
            Err(client_state_err!(
                Invalid {
                    field: "openrouter"
                },
                "profile settings do not match its provider kind"
            ))
        }
        (other, None) => Ok(ProviderView::Unknown(other.get())),
    }
}

pub(crate) fn model_server(server: ModelServerW) -> ModelServerView {
    ModelServerView {
        address: server.address,
        settings: ModelServerSettings {
            requests_at_once: server.settings.requests_at_once,
            order: QueueOrder::from_code(server.settings.order.get()),
            first_token_secs: server.settings.first_token_secs,
        },
    }
}

pub(crate) fn profile_view(master: MasterId, profile: ProfileInfo) -> Result<ProfileView, Error> {
    Ok(ProfileView {
        id: Q::new(master, profile.profile_id),
        name: profile.name,
        provider: provider(profile.provider_kind, profile.openrouter)?,
        model: profile.model,
        base_url: profile.base_url,
        server: profile.server,
        params: params(profile.params)?,
        has_secret: profile.has_secret == HasSecret::Yes,
        revision: profile.revision,
    })
}

/// `FIXED` needs a non-zero amount; `FREE` and `DYNAMIC` need zero.
fn price(field: &'static str, price: PriceW) -> Result<PriceView, Error> {
    let view = match price.kind {
        PriceKind::FREE if price.pico_usd == 0 => PriceView::Free,
        PriceKind::DYNAMIC if price.pico_usd == 0 => PriceView::Dynamic,
        PriceKind::FIXED if price.pico_usd > 0 => {
            PriceView::Fixed(CostView::from_pico(price.pico_usd))
        }
        PriceKind::FREE | PriceKind::DYNAMIC | PriceKind::FIXED => {
            return Err(client_state_err!(
                Invalid { field },
                "catalogue price is malformed"
            ));
        }
        other => PriceView::Unknown(other.get()),
    };
    Ok(view)
}

fn optional_price(field: &'static str, value: Option<PriceW>) -> Result<Option<PriceView>, Error> {
    value.map(|value| price(field, value)).transpose()
}

fn reasoning_support(support: ReasoningSupportW) -> ReasoningSupportView {
    ReasoningSupportView {
        mandatory: ReasoningRequirement::from_code(support.mandatory.get()),
        efforts: support
            .efforts
            .into_iter()
            .map(|level| ReasoningLevel::from_code(level.get()))
            .collect(),
        budget: ReasoningBudgetSupport::from_code(support.budget.get()),
    }
}

fn model(model: ModelInfoW) -> Result<ModelView, Error> {
    let expires_on = model
        .expires_on
        .map(|date| {
            CivilDate::parse(&date).ok_or_else(|| {
                client_state_err!(
                    Invalid {
                        field: "models.expires_on"
                    },
                    "catalogue date is not a calendar date"
                )
            })
        })
        .transpose()?;
    Ok(ModelView {
        pricing: ModelPricingView {
            prompt: price("models.prompt_pico_usd", model.prompt_pico_usd)?,
            completion: price("models.completion_pico_usd", model.completion_pico_usd)?,
            cache_read: optional_price("models.cache_read_pico_usd", model.cache_read_pico_usd)?,
            cache_write: optional_price("models.cache_write_pico_usd", model.cache_write_pico_usd)?,
            reasoning: optional_price("models.reasoning_pico_usd", model.reasoning_pico_usd)?,
            request: optional_price("models.request_pico_usd", model.request_pico_usd)?,
        },
        id: model.id,
        name: model.name,
        context_length: model.context_length,
        max_completion_tokens: model.max_completion_tokens,
        params: model
            .params
            .into_iter()
            .map(|param| ModelParam::from_code(param.get()))
            .collect(),
        reasoning: model.reasoning.map(reasoning_support),
        input: model
            .input
            .into_iter()
            .map(|modality| Modality::from_code(modality.get()))
            .collect(),
        expires_on,
    })
}

pub(crate) fn model_page(page: ModelPage) -> Result<ModelPageView, Error> {
    Ok(ModelPageView {
        models: page
            .models
            .into_iter()
            .map(model)
            .collect::<Result<_, _>>()?,
        next: page
            .next
            .map(|token| PageCursor(token.as_bytes().to_owned())),
        total: page.total,
        generation: page.generation,
        fetched_at: timestamp("fetched_at_ms", page.fetched_at_ms)?,
        freshness: CatalogFreshness::from_code(page.stale.get()),
        reset: PageReset::from_code(page.reset.get()),
    })
}

pub(crate) fn local_models(models: LocalModels) -> LocalModelsView {
    LocalModelsView {
        profile_id: models.profile_id,
        profile_revision: models.profile_revision,
        configured_model: models.configured_model,
        status: LocalModelListStatus::from_code(models.status.get()),
        models: models
            .models
            .into_iter()
            .map(|model| LocalModelView {
                id: model.id,
                context_window_tokens: model.context_window_tokens,
            })
            .collect(),
    }
}
