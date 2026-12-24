//! Model profiles: parameters, reasoning and per-provider settings.
use crate::prelude::*;

use id_base::{ProfileId, ServerAddress};

use super::super::codes::{
    DataCollection, FallbackPolicy, ParameterPolicy, ProviderKind, Quantization, QueueOrder,
    ReasoningLevel, ReasoningVisibility, Retention, SortBy, SortPartition, WindowSource,
};
use super::super::money::CostView;

/// How a profile configures reasoning.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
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

/// A model's context window and where its size came from.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ContextWindow {
    /// Size in tokens.
    pub tokens: u32,
    /// Where the size came from.
    pub source: WindowSource,
}

/// What a model server takes and who goes next.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ModelServerSettings {
    /// Requests at once, at least 1; `None` sets no limit.
    pub requests_at_once: Option<u16>,
    /// Order of the queue.
    pub order: QueueOrder,
    /// Seconds a started request may take to its first token.
    pub first_token_secs: u32,
}

/// A model server; its requests wait in one queue, whichever profile they use.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelServerView {
    /// Its address.
    pub address: ServerAddress,
    /// Its settings.
    pub settings: ModelServerSettings,
}

/// The model a profile runs and the address that serves it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelTarget {
    model: String,
    base_url: Option<String>,
}

impl ModelTarget {
    /// A target; surrounding spaces and a blank address do not count.
    pub fn new(model: &str, base_url: Option<&str>) -> Self {
        Self {
            model: model.trim().to_owned(),
            base_url: base_url
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(str::to_owned),
        }
    }

    /// The context window after a profile here moves to `next`, for which `reported` is known.
    ///
    /// A size a person set stays; one reported for another model or address does not.
    pub fn window_after(
        &self,
        next: &Self,
        current: Option<ContextWindow>,
        reported: Option<ContextWindow>,
    ) -> Option<ContextWindow> {
        match current {
            Some(window) if window.source == WindowSource::User => current,
            _ if reported.is_some() => reported,
            _ if self == next => current,
            _ => None,
        }
    }
}

/// Model parameters; `None` means the provider default.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProfileParams {
    /// Context window; `None` when unknown.
    pub context_window: Option<ContextWindow>,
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
            context_window: None,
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
    /// Server that gets the requests.
    pub server: ServerAddress,
    /// Parameters.
    pub params: ProfileParams,
    /// Whether a secret is stored.
    pub has_secret: bool,
    /// Revision for edit preconditions.
    pub revision: u32,
}

impl ProfileView {
    /// The model and address the profile uses.
    pub fn model_target(&self) -> ModelTarget {
        ModelTarget::new(&self.model, self.base_url.as_deref())
    }
}
