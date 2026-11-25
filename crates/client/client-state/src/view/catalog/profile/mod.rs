//! Model profiles: parameters, reasoning and per-provider settings.
use crate::prelude::*;

use id_base::ProfileId;

use super::super::codes::{
    DataCollection, FallbackPolicy, ParameterPolicy, ProviderKind, Quantization, ReasoningLevel,
    ReasoningVisibility, Retention, SortBy, SortPartition,
};
use super::super::money::CostView;

/// How a profile configures reasoning.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum ReasoningChoice {
    /// The provider default.
    #[default]
    Default,
    /// No reasoning.
    Off,
    /// Reasoning at this effort.
    Effort(ReasoningLevel),
    /// Reasoning within this many tokens, at least 1.
    Budget(u32),
    /// A mode this build does not know.
    Unknown(u16),
}

/// Model parameters; `None` means the provider default.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProfileParams {
    /// Context window in tokens.
    pub context_window_tokens: Option<u32>,
    /// Output token cap.
    pub max_output_tokens: Option<u32>,
    /// Temperature × 1000.
    pub temperature_milli: Option<u16>,
    /// Reasoning configuration.
    pub reasoning: ReasoningChoice,
    /// Whether reasoning text is returned.
    pub reasoning_visibility: ReasoningVisibility,
}

impl Default for ProfileParams {
    /// Provider defaults with reasoning text shown.
    fn default() -> Self {
        Self {
            context_window_tokens: None,
            max_output_tokens: None,
            temperature_milli: None,
            reasoning: ReasoningChoice::Default,
            reasoning_visibility: ReasoningVisibility::Shown,
        }
    }
}

/// OpenRouter routing settings; `None` and empty lists mean the OpenRouter default.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OpenRouterView {
    /// Fallback models in priority order.
    pub fallback_models: Vec<String>,
    /// Preferred provider order, as provider slugs.
    pub order: Vec<String>,
    /// Allowed providers.
    pub only: Vec<String>,
    /// Excluded providers.
    pub ignore: Vec<String>,
    /// Whether other providers may serve when the preferred ones fail.
    pub allow_fallbacks: Option<FallbackPolicy>,
    /// Whether providers must support every request parameter.
    pub require_parameters: Option<ParameterPolicy>,
    /// Whether providers that store or train on data are allowed.
    pub data_collection: Option<DataCollection>,
    /// Zero-data-retention requirement.
    pub zdr: Option<Retention>,
    /// Allowed quantizations.
    pub quantizations: Vec<Quantization>,
    /// Provider sort key.
    pub sort: Option<SortBy>,
    /// Sort partition; only with `sort`.
    pub sort_partition: Option<SortPartition>,
    /// Price cap per prompt token.
    pub max_prompt_price: Option<CostView>,
    /// Price cap per completion token.
    pub max_completion_price: Option<CostView>,
    /// Preferred minimum p50 throughput in tokens per second.
    pub min_throughput_tps: Option<u32>,
    /// Preferred maximum p50 latency in milliseconds.
    pub max_latency_ms: Option<u32>,
}

/// A profile's provider with the settings of its kind.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ProviderView {
    /// An OpenAI-compatible endpoint.
    OpenAi,
    /// OpenRouter with its routing settings.
    OpenRouter(Box<OpenRouterView>),
    /// A kind this build does not know; its settings are not shown.
    Unknown(u16),
}

impl ProviderView {
    /// The provider kind.
    pub const fn kind(&self) -> ProviderKind {
        match self {
            Self::OpenAi => ProviderKind::OpenAi,
            Self::OpenRouter(_) => ProviderKind::OpenRouter,
            Self::Unknown(code) => ProviderKind::Unknown(*code),
        }
    }

    /// The OpenRouter settings, for an OpenRouter profile.
    pub fn openrouter(&self) -> Option<&OpenRouterView> {
        match self {
            Self::OpenRouter(settings) => Some(settings),
            Self::OpenAi | Self::Unknown(_) => None,
        }
    }
}

/// A model profile; never its secret.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileView {
    /// The profile.
    pub id: Q<ProfileId>,
    /// Name.
    pub name: String,
    /// Provider and its settings.
    pub provider: ProviderView,
    /// Model.
    pub model: String,
    /// Custom base URL.
    pub base_url: Option<String>,
    /// Parameters.
    pub params: ProfileParams,
    /// Whether a secret is stored.
    pub has_secret: bool,
    /// Revision for edit preconditions.
    pub revision: u32,
}
