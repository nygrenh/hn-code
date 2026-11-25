//! Catalogue pages to wire `ModelPage`.
use crate::prelude::*;

use agent::{Modality, ModelDescriptor, ModelParam, ReasoningEffortName, ReasoningSupport};
use master_runtime::{CatalogFreshness, ModelPage, ModelPageCursor, PageContinuation};
use money_base::Price;
use protocol::{
    CatalogStale, ModalityCode, ModelInfoW, ModelParamCode, PageReset, PageToken, PriceKind,
    PriceW, ReasoningBudgetSupport, ReasoningLevel, ReasoningRequirement, ReasoningSupportW,
    WireBytes,
};

use super::millis;
use crate::wire::inbound::MODEL_TOKEN_LEN;

/// A page without models; the caller packs them to the frame budget.
pub(crate) fn model_page(page: &ModelPage) -> protocol::ModelPage {
    protocol::ModelPage {
        models: Vec::new(),
        next: page.next.map(model_page_token),
        total: page.total,
        generation: page.generation.get(),
        fetched_at_ms: millis(page.fetched_at),
        stale: match page.freshness {
            CatalogFreshness::Fresh => CatalogStale::FRESH,
            CatalogFreshness::Stale => CatalogStale::STALE,
        },
        reset: match page.continuation {
            PageContinuation::Continued => PageReset::CONTINUED,
            PageContinuation::Restarted => PageReset::RESET,
        },
        ext: Vec::new(),
    }
}

pub(crate) fn model_page_token(cursor: ModelPageCursor) -> PageToken {
    let mut bytes = Vec::with_capacity(MODEL_TOKEN_LEN);
    bytes.extend_from_slice(&cursor.generation().get().to_be_bytes());
    bytes.extend_from_slice(&cursor.offset().to_be_bytes());
    PageToken::new(WireBytes::new(bytes))
}

/// Parameters without a wire code are left out.
pub(crate) fn model_info(model: &ModelDescriptor) -> ModelInfoW {
    let pricing = &model.pricing;
    ModelInfoW {
        id: model.id.as_str().to_owned(),
        name: model.name.as_str().to_owned(),
        context_length: model.context_length,
        max_completion_tokens: model.max_completion_tokens,
        prompt_pico_usd: price(pricing.prompt),
        completion_pico_usd: price(pricing.completion),
        cache_read_pico_usd: pricing.input_cache_read.map(price),
        cache_write_pico_usd: pricing.input_cache_write.map(price),
        reasoning_pico_usd: pricing.internal_reasoning.map(price),
        request_pico_usd: pricing.request.map(price),
        params: model.supported.iter().filter_map(model_param).collect(),
        reasoning: model.reasoning.map(reasoning),
        input: model.input_modalities.iter().map(modality).collect(),
        expires_on: model.expires_on.map(|date| date.to_string()),
        ext: Vec::new(),
    }
}

fn price(price: Price) -> PriceW {
    match price.amount() {
        None => PriceW {
            kind: PriceKind::DYNAMIC,
            pico_usd: 0,
        },
        Some(amount) if amount.is_zero() => PriceW {
            kind: PriceKind::FREE,
            pico_usd: 0,
        },
        Some(amount) => PriceW {
            kind: PriceKind::FIXED,
            pico_usd: amount.as_pico(),
        },
    }
}

fn reasoning(support: ReasoningSupport) -> ReasoningSupportW {
    ReasoningSupportW {
        mandatory: if support.mandatory {
            ReasoningRequirement::MANDATORY
        } else {
            ReasoningRequirement::OPTIONAL
        },
        efforts: support.efforts.iter().map(effort).collect(),
        budget: if support.supports_budget {
            ReasoningBudgetSupport::SUPPORTED
        } else {
            ReasoningBudgetSupport::UNSUPPORTED
        },
    }
}

const fn effort(effort: ReasoningEffortName) -> ReasoningLevel {
    match effort {
        ReasoningEffortName::Minimal => ReasoningLevel::MINIMAL,
        ReasoningEffortName::Low => ReasoningLevel::LOW,
        ReasoningEffortName::Medium => ReasoningLevel::MEDIUM,
        ReasoningEffortName::High => ReasoningLevel::HIGH,
        ReasoningEffortName::XHigh => ReasoningLevel::XHIGH,
        ReasoningEffortName::Max => ReasoningLevel::MAX,
    }
}

const fn model_param(param: ModelParam) -> Option<ModelParamCode> {
    Some(match param {
        ModelParam::Tools => ModelParamCode::TOOLS,
        ModelParam::ToolChoice => ModelParamCode::TOOL_CHOICE,
        ModelParam::Reasoning => ModelParamCode::REASONING,
        ModelParam::IncludeReasoning => ModelParamCode::INCLUDE_REASONING,
        ModelParam::Temperature => ModelParamCode::TEMPERATURE,
        ModelParam::MaxTokens => ModelParamCode::MAX_TOKENS,
        ModelParam::StructuredOutputs => ModelParamCode::STRUCTURED_OUTPUTS,
        ModelParam::ResponseFormat => ModelParamCode::RESPONSE_FORMAT,
        ModelParam::Seed => ModelParamCode::SEED,
        ModelParam::TopP => ModelParamCode::TOP_P,
        ModelParam::TopK
        | ModelParam::Stop
        | ModelParam::FrequencyPenalty
        | ModelParam::PresencePenalty => return None,
    })
}

const fn modality(modality: Modality) -> ModalityCode {
    match modality {
        Modality::Text => ModalityCode::TEXT,
        Modality::Image => ModalityCode::IMAGE,
        Modality::File => ModalityCode::FILE,
        Modality::Audio => ModalityCode::AUDIO,
        Modality::Video => ModalityCode::VIDEO,
    }
}
