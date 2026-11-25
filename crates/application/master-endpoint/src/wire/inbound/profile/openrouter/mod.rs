//! OpenRouter routing settings to the domain. Extension tails are ignored.
use crate::prelude::*;

use catalog::{
    DataCollection, FallbackModels, FallbackPolicy, LatencyMillis, MaxPrice, ModelName,
    OpenRouterSettings, ParameterPolicy, ProviderRouting, ProviderRoutingParts, ProviderSlug,
    Quantization, RetentionPolicy, RoutingSort, SortBy, SortPartition, TokensPerSecond,
};
use money_base::PicoUsd;
use protocol::{
    DataCollectionCode, FallbackPolicyCode, OpenRouterSettingsW, ParameterPolicyCode,
    QuantizationCode, RetentionCode, SortByCode, SortPartitionCode, WireError,
};

use super::check;
use crate::wire::errors::malformed_request;

pub(super) fn settings(wire: &OpenRouterSettingsW) -> Result<OpenRouterSettings, WireError> {
    let fallback_models = wire
        .fallback_models
        .iter()
        .map(|model| {
            check(
                "openrouter.fallback_models",
                ModelName::try_from(model.as_str()),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let fallback_models = check(
        "openrouter.fallback_models",
        FallbackModels::try_from(fallback_models),
    )?;
    let parts = ProviderRoutingParts {
        order: slugs("openrouter.order", &wire.order)?,
        only: slugs("openrouter.only", &wire.only)?,
        ignore: slugs("openrouter.ignore", &wire.ignore)?,
        allow_fallbacks: match wire.allow_fallbacks {
            None => FallbackPolicy::Default,
            Some(FallbackPolicyCode::ALLOW) => FallbackPolicy::Allow,
            Some(FallbackPolicyCode::DENY) => FallbackPolicy::Deny,
            Some(_) => return Err(malformed_request("openrouter.allow_fallbacks")),
        },
        require_parameters: match wire.require_parameters {
            None => ParameterPolicy::Default,
            Some(ParameterPolicyCode::REQUIRE) => ParameterPolicy::Require,
            Some(_) => return Err(malformed_request("openrouter.require_parameters")),
        },
        data_collection: match wire.data_collection {
            None => DataCollection::Default,
            Some(DataCollectionCode::ALLOW) => DataCollection::Allow,
            Some(DataCollectionCode::DENY) => DataCollection::Deny,
            Some(_) => return Err(malformed_request("openrouter.data_collection")),
        },
        zdr: match wire.zdr {
            None => RetentionPolicy::Default,
            Some(RetentionCode::ZERO_RETENTION_ONLY) => RetentionPolicy::ZeroRetentionOnly,
            Some(_) => return Err(malformed_request("openrouter.zdr")),
        },
        quantizations: wire
            .quantizations
            .iter()
            .map(|code| quantization(*code))
            .collect::<Result<_, _>>()?,
        sort: sort(wire.sort, wire.sort_partition)?,
        max_price: max_price(wire.max_prompt_pico_usd, wire.max_completion_pico_usd)?,
        preferred_min_throughput: wire
            .min_throughput_tps
            .map(|tps| {
                check(
                    "openrouter.min_throughput_tps",
                    TokensPerSecond::try_from(tps),
                )
            })
            .transpose()?,
        preferred_max_latency: wire
            .max_latency_ms
            .map(|ms| check("openrouter.max_latency_ms", LatencyMillis::try_from(ms)))
            .transpose()?,
    };
    let routing = ProviderRouting::new(parts).map_err(|error| routing_error(&error))?;
    Ok(OpenRouterSettings::new(fallback_models, routing))
}

fn slugs(field: &'static str, values: &[String]) -> Result<Vec<ProviderSlug>, WireError> {
    values
        .iter()
        .map(|slug| check(field, ProviderSlug::try_from(slug.as_str())))
        .collect()
}

fn quantization(code: QuantizationCode) -> Result<Quantization, WireError> {
    Ok(match code {
        QuantizationCode::INT4 => Quantization::Int4,
        QuantizationCode::INT8 => Quantization::Int8,
        QuantizationCode::FP4 => Quantization::Fp4,
        QuantizationCode::FP6 => Quantization::Fp6,
        QuantizationCode::FP8 => Quantization::Fp8,
        QuantizationCode::FP16 => Quantization::Fp16,
        QuantizationCode::BF16 => Quantization::Bf16,
        QuantizationCode::FP32 => Quantization::Fp32,
        QuantizationCode::UNKNOWN => Quantization::Unknown,
        _ => return Err(malformed_request("openrouter.quantizations")),
    })
}

/// A missing partition takes OpenRouter's default, `model`.
fn sort(
    by: Option<SortByCode>,
    partition: Option<SortPartitionCode>,
) -> Result<Option<RoutingSort>, WireError> {
    let Some(by) = by else {
        return match partition {
            None => Ok(None),
            Some(_) => Err(malformed_request("openrouter.sort_partition")),
        };
    };
    let by = match by {
        SortByCode::PRICE => SortBy::Price,
        SortByCode::THROUGHPUT => SortBy::Throughput,
        SortByCode::LATENCY => SortBy::Latency,
        _ => return Err(malformed_request("openrouter.sort")),
    };
    let partition = match partition {
        None | Some(SortPartitionCode::MODEL) => SortPartition::Model,
        Some(SortPartitionCode::NONE) => SortPartition::None,
        Some(_) => return Err(malformed_request("openrouter.sort_partition")),
    };
    Ok(Some(RoutingSort { by, partition }))
}

fn max_price(prompt: Option<u64>, completion: Option<u64>) -> Result<Option<MaxPrice>, WireError> {
    if prompt.is_none() && completion.is_none() {
        return Ok(None);
    }
    check(
        "openrouter.max_prompt_pico_usd",
        MaxPrice::new(
            prompt.map(PicoUsd::from_pico),
            completion.map(PicoUsd::from_pico),
        ),
    )
    .map(Some)
}

/// Names the wire list a cross-field routing rule rejected.
fn routing_error(error: &catalog::Error) -> WireError {
    let field = match error.kind() {
        catalog::ErrorKind::Invalid { field } => match field {
            "provider_order" => "openrouter.order",
            "provider_only" => "openrouter.only",
            "provider_ignore" => "openrouter.ignore",
            "quantizations" => "openrouter.quantizations",
            _ => "openrouter",
        },
        _ => "openrouter",
    };
    malformed_request(field)
}
