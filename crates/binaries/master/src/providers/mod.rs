//! The model provider factory: profiles of an OpenAI-compatible kind become
//! `tau-agent-openai` providers.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use agent::ModelProvider;
use agent_openai::{OpenAiConfig, ReasoningEffort};
use catalog::{ModelProfile, ReasoningEffort as ProfileEffort};
use key_store::ProviderSecret;
use master_runtime::ModelProviderFactory;
use observe_base::tracing::warn;

/// The provider kinds this master builds, advertised to clients.
pub(crate) const KINDS: [&str; 2] = [OPENAI, OPENROUTER];
const OPENAI: &str = "openai";
const OPENROUTER: &str = "openrouter";
/// Sent as the bearer token for profiles stored without a secret (local servers).
const NO_SECRET_KEY: &str = "unused";

/// Builds OpenAI-compatible providers.
#[derive(Debug, Default)]
pub(crate) struct OpenAiFactory;

impl ModelProviderFactory for OpenAiFactory {
    fn build(
        &self,
        profile: &ModelProfile,
        secret: Option<&ProviderSecret>,
    ) -> Result<Option<Arc<dyn ModelProvider>>, master_runtime::Error> {
        let parts = profile.parts();
        let kind = parts.provider_kind.as_str();
        if !KINDS.contains(&kind) {
            return Ok(None);
        }
        let key = match secret {
            Some(secret) => match std::str::from_utf8(secret.expose()) {
                Ok(key) => key,
                Err(_invalid) => {
                    warn!(profile = %parts.profile_id, "provider secret is not utf-8");
                    return Ok(None);
                }
            },
            None => NO_SECRET_KEY,
        };
        let base_url = parts.base_url.as_ref().map(|url| url.as_str().to_owned());
        let model = parts.model.as_str();
        let config = match (kind, base_url) {
            (OPENROUTER, None) => OpenAiConfig::try_new_openrouter(key, model),
            (_, base_url) => OpenAiConfig::try_new_with_base_url(key, model, base_url),
        };
        let config = config.and_then(|config| with_params(config, profile));
        let config = match config {
            Ok(config) => config,
            Err(error) => {
                warn!(profile = %parts.profile_id, error = %error, "profile is unusable");
                return Ok(None);
            }
        };
        agent_openai::model_provider(config)
            .map(Some)
            .map_err(|error| {
                master_runtime::Error::new_with_source(
                    master_runtime::ErrorKind::Provider,
                    "provider not built",
                    Some(Box::new(error)),
                )
            })
    }
}

fn with_params(
    mut config: OpenAiConfig,
    profile: &ModelProfile,
) -> Result<OpenAiConfig, agent_openai::Error> {
    let params = profile.parts().params;
    if let Some(tokens) = params.max_output_tokens {
        config = config.with_max_tokens(tokens.get())?;
    }
    if let Some(milli) = params.temperature_milli {
        config = config.with_temperature(f32::from(milli.get()) / 1000.0)?;
    }
    if let Some(effort) = params.reasoning_effort {
        config = config.with_reasoning_effort(match effort {
            ProfileEffort::Low => ReasoningEffort::Low,
            ProfileEffort::Medium => ReasoningEffort::Medium,
            ProfileEffort::High => ReasoningEffort::High,
        });
    }
    Ok(config)
}
