//! Rules that depend on a profile's provider kind.
use crate::prelude::*;

use crate::{
    ModelProfileParts, ProviderSettings, ReasoningConfig, ReasoningEffort, ReasoningVisibility,
};

/// Checks the kind-specific reasoning support and the fallback-model rule.
pub(super) fn check_provider(parts: &ModelProfileParts) -> Result<(), Error> {
    match &parts.provider {
        ProviderSettings::OpenAi => check_openai_reasoning(parts),
        ProviderSettings::OpenRouter(settings) => {
            if settings.fallback_models().contains(&parts.model) {
                return Err(catalog_err!(
                    Invalid {
                        field: "fallback_models"
                    },
                    "a fallback model is the primary model"
                ));
            }
            Ok(())
        }
    }
}

/// OpenAI-compatible endpoints take only an effort up to high, and always show it.
fn check_openai_reasoning(parts: &ModelProfileParts) -> Result<(), Error> {
    let reason = match (parts.params.reasoning, parts.params.reasoning_visibility) {
        (_, ReasoningVisibility::Hidden) => "openai profiles cannot hide reasoning",
        (ReasoningConfig::Budget(_), _) => "openai profiles cannot set a reasoning budget",
        (ReasoningConfig::Effort(ReasoningEffort::XHigh | ReasoningEffort::Max), _) => {
            "openai profiles support reasoning effort up to high"
        }
        _ => return Ok(()),
    };
    Err(catalog_err!(Invalid { field: "reasoning" }, reason))
}
