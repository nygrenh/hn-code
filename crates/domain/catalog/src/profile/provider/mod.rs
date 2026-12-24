//! The closed set of provider kinds and their per-kind settings.
use crate::prelude::*;

use crate::OpenRouterSettings;

named_enum!(
    /// A provider factory. Stored and sent under [`ProviderKind::as_str`]; an unknown
    /// name is invalid input or corrupt storage.
    ProviderKind,
    "provider_kind" {
        /// An OpenAI-compatible endpoint: OpenAI itself or a local server via `base_url`.
        OpenAi => "openai",
        /// OpenRouter, with routing and fallback settings.
        OpenRouter => "openrouter",
    }
);

/// A profile's provider kind with the settings only that kind has.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ProviderSettings {
    /// An OpenAI-compatible endpoint; it has no kind-specific settings.
    OpenAi,
    /// OpenRouter.
    OpenRouter(OpenRouterSettings),
}

impl ProviderKind {
    /// Returns the base URL of a profile that sets none.
    #[must_use]
    pub const fn usual_base_url(self) -> &'static str {
        match self {
            Self::OpenAi => "https://api.openai.com",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
        }
    }
}

impl ProviderSettings {
    /// Returns the provider kind.
    #[must_use]
    pub const fn kind(&self) -> ProviderKind {
        match self {
            Self::OpenAi => ProviderKind::OpenAi,
            Self::OpenRouter(_) => ProviderKind::OpenRouter,
        }
    }

    /// Returns the OpenRouter settings when the kind is OpenRouter.
    #[must_use]
    pub const fn openrouter(&self) -> Option<&OpenRouterSettings> {
        match self {
            Self::OpenAi => None,
            Self::OpenRouter(settings) => Some(settings),
        }
    }
}

impl From<OpenRouterSettings> for ProviderSettings {
    fn from(settings: OpenRouterSettings) -> Self {
        Self::OpenRouter(settings)
    }
}
