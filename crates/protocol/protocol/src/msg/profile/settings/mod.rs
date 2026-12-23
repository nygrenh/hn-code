//! Profile parameters: reasoning and OpenRouter routing settings.
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use crate::types::{
    DataCollectionCode, Ext, FallbackPolicyCode, ParameterPolicyCode, ProviderKindCode,
    QuantizationCode, ReasoningLevel, ReasoningModeCode, ReasoningVisibilityCode, RetentionCode,
    SortByCode, SortPartitionCode, WindowSourceCode, ext_list,
};
use crate::validate::{BoundReason, bound, count, range, text_list};

/// Most fallback models of an OpenRouter profile.
pub const MAX_FALLBACK_MODELS: usize = 8;
/// Most provider slugs in each of `order`, `only` and `ignore`.
pub const MAX_PROVIDER_SLUGS: usize = 16;
/// Most bytes of a provider slug.
pub const MAX_PROVIDER_SLUG: usize = 64;
/// Most quantization codes of an OpenRouter profile.
pub const MAX_QUANTIZATIONS: usize = 16;
pub(crate) const MAX_MODEL: usize = 128;

/// Reasoning configuration of a profile.
///
/// `effort` is set iff `mode` is `EFFORT`; `budget_tokens` iff `BUDGET`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasoningW {
    /// Mode.
    pub mode: ReasoningModeCode,
    /// Effort for `EFFORT`.
    pub effort: Option<ReasoningLevel>,
    /// Token budget for `BUDGET`, at least 1.
    pub budget_tokens: Option<u32>,
    /// Whether reasoning text is returned.
    pub visibility: ReasoningVisibilityCode,
}

impl Default for ReasoningW {
    fn default() -> Self {
        Self {
            mode: ReasoningModeCode::DEFAULT,
            effort: None,
            budget_tokens: None,
            visibility: ReasoningVisibilityCode::SHOWN,
        }
    }
}

impl Validate for ReasoningW {
    fn validate(&self) -> Result<(), Error> {
        if let Some(budget) = self.budget_tokens {
            range("reasoning.budget_tokens", budget, 1, u32::MAX)?;
        }
        // Unknown modes are left to the endpoint, which rejects them.
        let (effort, budget) = match self.mode {
            ReasoningModeCode::EFFORT => (true, false),
            ReasoningModeCode::BUDGET => (false, true),
            ReasoningModeCode::DEFAULT | ReasoningModeCode::OFF => (false, false),
            _ => return Ok(()),
        };
        if self.effort.is_some() != effort {
            return Err(bound("reasoning.effort", BoundReason::Malformed));
        }
        if self.budget_tokens.is_some() != budget {
            return Err(bound("reasoning.budget_tokens", BoundReason::Malformed));
        }
        Ok(())
    }
}

/// A profile's context window; the endpoint checks its bounds and source.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextWindowW {
    /// Size in tokens.
    pub tokens: u32,
    /// Where the size came from.
    pub source: WindowSourceCode,
}

/// Model call parameters; `None` = provider default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileParamsW {
    /// Context window; `None` = unknown.
    pub context_window: Option<ContextWindowW>,
    /// Output token cap.
    pub max_output_tokens: Option<u32>,
    /// Temperature × 1000 (no floats on the wire).
    pub temperature_milli: Option<u16>,
    /// Reasoning configuration.
    pub reasoning: ReasoningW,
}

impl Validate for ProfileParamsW {
    fn validate(&self) -> Result<(), Error> {
        self.reasoning.validate()
    }
}

/// OpenRouter routing settings; `None` and empty lists mean the OpenRouter default.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenRouterSettingsW {
    /// Fallback models in priority order, at most 8, each 1..128 bytes.
    pub fallback_models: Vec<String>,
    /// Preferred provider order, at most 16 slugs of 1..64 bytes.
    pub order: Vec<String>,
    /// Allowed providers, at most 16 slugs.
    pub only: Vec<String>,
    /// Excluded providers, at most 16 slugs.
    pub ignore: Vec<String>,
    /// `allow_fallbacks`.
    pub allow_fallbacks: Option<FallbackPolicyCode>,
    /// `require_parameters`.
    pub require_parameters: Option<ParameterPolicyCode>,
    /// `data_collection`.
    pub data_collection: Option<DataCollectionCode>,
    /// `zdr`.
    pub zdr: Option<RetentionCode>,
    /// Allowed quantizations, at most 16.
    pub quantizations: Vec<QuantizationCode>,
    /// Provider sort key.
    pub sort: Option<SortByCode>,
    /// Sort partition; only with `sort`.
    pub sort_partition: Option<SortPartitionCode>,
    /// Price cap per prompt token in pico-USD.
    pub max_prompt_pico_usd: Option<u64>,
    /// Price cap per completion token in pico-USD.
    pub max_completion_pico_usd: Option<u64>,
    /// Preferred minimum p50 throughput in tokens per second.
    pub min_throughput_tps: Option<u32>,
    /// Preferred maximum p50 latency in milliseconds.
    pub max_latency_ms: Option<u32>,
    /// Extensions.
    pub ext: Vec<Ext>,
}

impl Validate for OpenRouterSettingsW {
    fn validate(&self) -> Result<(), Error> {
        non_empty_list(
            "openrouter.fallback_models",
            &self.fallback_models,
            MAX_FALLBACK_MODELS,
            MAX_MODEL,
        )?;
        non_empty_list(
            "openrouter.order",
            &self.order,
            MAX_PROVIDER_SLUGS,
            MAX_PROVIDER_SLUG,
        )?;
        non_empty_list(
            "openrouter.only",
            &self.only,
            MAX_PROVIDER_SLUGS,
            MAX_PROVIDER_SLUG,
        )?;
        non_empty_list(
            "openrouter.ignore",
            &self.ignore,
            MAX_PROVIDER_SLUGS,
            MAX_PROVIDER_SLUG,
        )?;
        count(
            "openrouter.quantizations",
            self.quantizations.len(),
            0,
            MAX_QUANTIZATIONS,
        )?;
        if self.sort.is_none() && self.sort_partition.is_some() {
            return Err(bound("openrouter.sort_partition", BoundReason::Malformed));
        }
        ext_list(&self.ext)
    }
}

/// A list of at most `max` entries, each 1..=`entry_max` bytes.
fn non_empty_list(
    field: &'static str,
    items: &[String],
    max: usize,
    entry_max: usize,
) -> Result<(), Error> {
    text_list(field, items, 0, max, entry_max)?;
    if items.iter().any(String::is_empty) {
        return Err(bound(field, BoundReason::TooShort));
    }
    Ok(())
}

/// Checks that `settings` is present iff `kind` is OpenRouter.
pub(crate) fn kind_settings(
    kind: ProviderKindCode,
    settings: Option<&OpenRouterSettingsW>,
) -> Result<(), Error> {
    if (kind == ProviderKindCode::OPENROUTER) != settings.is_some() {
        return Err(bound("openrouter", BoundReason::Malformed));
    }
    settings.map_or(Ok(()), Validate::validate)
}
