//! The model provider factory and catalogue sources: each profile becomes a provider
//! of its kind's adapter, and OpenRouter also lists its models.
use crate::prelude::*;

use std::sync::Arc;

use agent::{
    LocalModel, ModelProvider,
    re_exports::{BoxFuture, CancellationToken},
};
use catalog::{BaseUrl, ModelProfile, ProviderKind, ProviderSettings};
use key_store::ProviderSecret;
use master_runtime::{ModelCatalogs, ModelProviderFactory};
use observe_base::tracing::warn;

pub(crate) use openai::openai_config;
pub(crate) use openrouter::openrouter_config;

mod openai;
mod openrouter;

/// The provider kinds this master builds, advertised to clients.
pub(crate) const KINDS: &[ProviderKind] = ProviderKind::ALL;

/// Builds each profile's provider with the adapter of its kind.
#[derive(Debug, Default)]
pub(crate) struct Providers;

impl ModelProviderFactory for Providers {
    fn probe_local_models<'a>(
        &'a self,
        base_url: &'a BaseUrl,
        api_key: Option<&'a str>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<Option<Vec<LocalModel>>, agent::Error>> {
        Box::pin(agent_openai::probe_local_models(
            base_url.as_str(),
            api_key,
            cancel,
        ))
    }

    fn build(
        &self,
        profile: &ModelProfile,
        secret: Option<&ProviderSecret>,
    ) -> Result<Option<Arc<dyn ModelProvider>>, master_runtime::Error> {
        let parts = profile.parts();
        let key = match secret.map(|secret| std::str::from_utf8(secret.expose())) {
            Some(Ok(key)) => Some(key),
            Some(Err(_invalid)) => {
                warn!(profile = %parts.profile_id, "provider secret is not utf-8");
                return Ok(None);
            }
            None => None,
        };
        let built = match &parts.provider {
            ProviderSettings::OpenAi => match openai_config(profile, key) {
                Ok(config) => agent_openai::model_provider(config).map_err(provider_error),
                Err(error) => return Ok(unusable(profile, &error)),
            },
            ProviderSettings::OpenRouter(settings) => {
                let Some(key) = key else {
                    warn!(profile = %parts.profile_id, "openrouter profile has no secret");
                    return Ok(None);
                };
                match openrouter_config(profile, settings, key) {
                    Ok(config) => agent_openrouter::model_provider(config).map_err(provider_error),
                    Err(error) => return Ok(unusable(profile, &error)),
                }
            }
        };
        built.map(Some)
    }
}

/// Logs why the adapter refused a profile's settings.
fn unusable(
    profile: &ModelProfile,
    error: &dyn std::error::Error,
) -> Option<Arc<dyn ModelProvider>> {
    warn!(profile = %profile.parts().profile_id, error = %error, "profile is unusable");
    None
}

fn provider_error(error: impl std::error::Error + Send + Sync + 'static) -> master_runtime::Error {
    master_runtime::Error::new_with_source(
        master_runtime::ErrorKind::Provider,
        "provider not built",
        Some(Box::new(error)),
    )
}

/// The model catalogue sources: OpenRouter's public model list, nothing for OpenAI.
///
/// # Errors
///
/// `Runtime` when the OpenRouter source cannot be built. No request is made.
pub(crate) fn catalogs() -> Result<ModelCatalogs, Error> {
    let openrouter = agent_openrouter::model_catalog_source(None)
        .map_err(|error| master_err!(Runtime, "openrouter catalogue not built", error))?;
    let mut catalogs = ModelCatalogs::new();
    catalogs
        .register(ProviderKind::OpenRouter, openrouter)
        .map_err(|error| master_err!(Runtime, "catalogue source not registered", error))?;
    Ok(catalogs)
}
