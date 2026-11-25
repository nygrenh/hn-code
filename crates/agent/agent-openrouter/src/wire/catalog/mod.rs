//! The `GET /models` envelope and model objects.
use crate::prelude::*;

use agent::{
    CatalogDate, CatalogModelId, CatalogModelName, Modality, ModalitySet, ModelDescriptor,
    ModelParam, ModelPricing, ReasoningEffortName, ReasoningEfforts, ReasoningSupport,
    SupportedParams,
};
use json_base::serde_json::{Value, value::RawValue};
use money_base::Price;
use serde::Deserialize;
use time_base::Timestamp;

const MILLIS_PER_SECOND: i64 = 1000;

/// Entries stay raw so one malformed model does not reject the list.
#[derive(Debug, Deserialize)]
pub(crate) struct ModelsEnvelope {
    pub(crate) data: Vec<Box<RawValue>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct WireModel {
    id: String,
    name: String,
    created: i64,
    context_length: Option<u64>,
    architecture: Option<WireArchitecture>,
    pricing: WirePricing,
    top_provider: Option<WireTopProvider>,
    supported_parameters: Option<Vec<String>>,
    reasoning: Option<WireReasoningSupport>,
    expiration_date: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireArchitecture {
    input_modalities: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct WirePricing {
    prompt: Value,
    completion: Value,
    request: Option<Value>,
    internal_reasoning: Option<Value>,
    input_cache_read: Option<Value>,
    input_cache_write: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct WireTopProvider {
    context_length: Option<u64>,
    max_completion_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct WireReasoningSupport {
    mandatory: Option<bool>,
    supported_efforts: Option<Vec<String>>,
    supports_max_tokens: Option<bool>,
}

impl TryFrom<WireModel> for ModelDescriptor {
    type Error = Error;

    /// Validates one model entry; unknown parameter and modality names are ignored.
    fn try_from(model: WireModel) -> Result<Self, Error> {
        let top = model.top_provider.as_ref();
        let context_length = model
            .context_length
            .or_else(|| top.and_then(|top| top.context_length));
        let supported: SupportedParams = model
            .supported_parameters
            .unwrap_or_default()
            .iter()
            .filter_map(|name| ModelParam::from_name(name))
            .collect();
        let input_modalities: ModalitySet = model
            .architecture
            .and_then(|architecture| architecture.input_modalities)
            .unwrap_or_default()
            .iter()
            .filter_map(|name| Modality::from_name(name))
            .collect();
        let created = model
            .created
            .checked_mul(MILLIS_PER_SECOND)
            .and_then(|millis| Timestamp::from_unix_millis(millis).ok())
            .ok_or_else(|| invalid("catalogue model creation time is invalid"))?;
        Ok(Self {
            id: CatalogModelId::try_new(model.id).map_err(invalid_entry)?,
            name: CatalogModelName::try_new(model.name).map_err(invalid_entry)?,
            context_length: context_length.map(tokens).transpose()?,
            max_completion_tokens: top
                .and_then(|top| top.max_completion_tokens)
                .map(tokens)
                .transpose()?,
            pricing: pricing(&model.pricing)?,
            supported,
            reasoning: model.reasoning.map(reasoning_support),
            input_modalities,
            expires_on: model
                .expiration_date
                .as_deref()
                .map(str::parse::<CatalogDate>)
                .transpose()
                .map_err(invalid_entry)?,
            created,
        })
    }
}

fn pricing(pricing: &WirePricing) -> Result<ModelPricing, Error> {
    let optional = |value: &Option<Value>| match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => price(value).map(Some),
    };
    Ok(ModelPricing {
        prompt: price(&pricing.prompt)?,
        completion: price(&pricing.completion)?,
        input_cache_read: optional(&pricing.input_cache_read)?,
        input_cache_write: optional(&pricing.input_cache_write)?,
        internal_reasoning: optional(&pricing.internal_reasoning)?,
        request: optional(&pricing.request)?,
    })
}

// Prices are documented as decimal strings; plain numbers are accepted too.
fn price(value: &Value) -> Result<Price, Error> {
    let parsed = match value {
        Value::String(text) => Price::parse(text),
        Value::Number(number) => Price::parse(&number.to_string()),
        _ => return Err(invalid("catalogue price is not a decimal")),
    };
    parsed.map_err(|error| {
        agent_openrouter_err!(InvalidResponse, "catalogue price is invalid", error)
    })
}

fn reasoning_support(wire: WireReasoningSupport) -> ReasoningSupport {
    let efforts: ReasoningEfforts = wire
        .supported_efforts
        .unwrap_or_default()
        .iter()
        .filter_map(|name| ReasoningEffortName::from_name(name))
        .collect();
    ReasoningSupport {
        mandatory: wire.mandatory.unwrap_or(false),
        efforts,
        supports_budget: wire.supports_max_tokens.unwrap_or(false),
    }
}

fn tokens(count: u64) -> Result<u32, Error> {
    u32::try_from(count).map_err(|error| {
        agent_openrouter_err!(InvalidResponse, "catalogue token count is too large", error)
    })
}

fn invalid(message: &'static str) -> Error {
    agent_openrouter_err!(InvalidResponse, message)
}

fn invalid_entry(error: agent::Error) -> Error {
    agent_openrouter_err!(InvalidResponse, "catalogue model entry is invalid", error)
}
