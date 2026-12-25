//! The [`ModelResolver`] port: profile lookup, secret fetch and a bounded provider cache.
use crate::prelude::*;

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use agent::ModelProvider;
use base::BoxFuture;
use catalog::{ModelProfile, ProfileParams, ProviderKind, Revision, SecretState};
use id_base::ProfileId;
use key_store::{KeyAlias, ProviderSecret};
use session::{ModelChoice, re_exports::BoundedText};
use session_runtime::{
    ModelResolver, ModelUnusable, NamedModel, ResolvedModel,
    re_exports::{ASSUMED_BYTES_PER_TOKEN, ContextBudget, WindowSource},
};

use crate::{resources::Resources, shared::Shared};

pub use local::{LocalModelsReport, LocalModelsStatus};

mod local;

#[cfg(test)]
mod tests;

/// The share of the window kept free for a reply without a configured limit.
const REPLY_SHARE: u64 = 8;
/// The most tokens kept free for such a reply.
const MAX_REPLY_RESERVE: u64 = 32 * 1024;

/// Resolves profiles to providers for session actors.
pub(crate) struct Resolver {
    shared: Arc<Shared>,
    resources: Arc<Resources>,
    cache: Mutex<Cache>,
}

#[derive(Default)]
struct Cache {
    built: HashMap<ProfileId, (Revision, Arc<dyn ModelProvider>)>,
    order: VecDeque<ProfileId>,
}

impl fmt::Debug for Resolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Resolver")
            .field("cached", &self.lock().built.len())
            .finish_non_exhaustive()
    }
}

impl Resolver {
    pub(crate) fn new(shared: Arc<Shared>, resources: Arc<Resources>) -> Self {
        Self {
            shared,
            resources,
            cache: Mutex::new(Cache::default()),
        }
    }

    /// Drops the cached provider of `profile` after a change to it.
    pub(crate) fn invalidate(&self, profile: ProfileId) {
        let mut cache = self.lock();
        cache.built.remove(&profile);
        cache.order.retain(|cached| *cached != profile);
    }

    async fn resolve_profile(
        &self,
        profile: Option<ProfileId>,
    ) -> Result<Option<ResolvedModel>, Error> {
        let shared = &self.shared;
        let profile_id = match profile {
            Some(profile_id) => profile_id,
            None => match shared
                .call(shared.store().load_master(), "master read failed")
                .await?
            {
                Some(master) => match master.parts().defaults.default_profile {
                    Some(profile_id) => profile_id,
                    None => return Ok(None),
                },
                None => return Ok(None),
            },
        };
        let profile = match shared
            .call(
                shared.store().get_profile(profile_id),
                "profile read failed",
            )
            .await
        {
            Ok(profile) => profile,
            Err(error) if is_not_found(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(provider) = self.provider(&profile).await? else {
            return Ok(None);
        };
        let address = profile.server().clone();
        let server = shared
            .call(
                shared.store().get_model_server(address),
                "model server read failed",
            )
            .await?;
        self.resources.models().configure(&server);
        let parts = profile.parts();
        let choice = ModelChoice {
            profile_id,
            provider_kind: BoundedText::new(parts.provider.kind().as_str()).map_err(|source| {
                master_runtime_err!(
                    Invalid {
                        field: "provider_kind"
                    },
                    "provider kind too long",
                    source
                )
            })?,
            model: BoundedText::new(parts.model.as_str()).map_err(|source| {
                master_runtime_err!(Invalid { field: "model" }, "model name too long", source)
            })?,
        };
        let budget = context_budget(parts.params);
        Ok(Some(ResolvedModel {
            choice,
            first_event_max: Duration::from_secs(server.settings.first_token.get().into()),
            server: server.address,
            provider,
            budget,
            system: None,
        }))
    }

    /// Why the profile leads to no provider.
    async fn unusable(&self, profile: ProfileId) -> Result<ModelUnusable, Error> {
        let shared = &self.shared;
        let read = shared.call(shared.store().get_profile(profile), "profile read failed");
        Ok(match read.await {
            Err(error) if is_not_found(&error) => ModelUnusable::ProfileRemoved,
            Err(error) => return Err(error),
            Ok(profile) => match profile.parts().secret {
                SecretState::None
                    if profile.parts().provider.kind() == ProviderKind::OpenRouter =>
                {
                    ModelUnusable::SecretMissing
                }
                SecretState::None | SecretState::Set(_) => ModelUnusable::InvalidProfile,
            },
        })
    }

    async fn provider(
        &self,
        profile: &ModelProfile,
    ) -> Result<Option<Arc<dyn ModelProvider>>, Error> {
        let parts = profile.parts();
        if let Some((revision, provider)) = self.lock().built.get(&parts.profile_id)
            && *revision == parts.revision
        {
            return Ok(Some(Arc::clone(provider)));
        }
        let secret = match &parts.secret {
            SecretState::None => None,
            SecretState::Set(credential) => Some(self.secret(credential.as_str()).await?),
        };
        let built = self
            .shared
            .ports
            .providers
            .build(profile, secret.as_ref())?;
        drop(secret);
        if let Some(provider) = &built {
            self.remember(parts.profile_id, parts.revision, Arc::clone(provider));
        }
        Ok(built)
    }

    /// Reads the active provider secret on the blocking pool.
    async fn secret(&self, credential: &str) -> Result<ProviderSecret, Error> {
        let alias = KeyAlias::parse(credential)
            .map_err(|source| Error::key_store(source, "stored credential reference is invalid"))?;
        let keys = Arc::clone(&self.shared.ports.keys);
        self.shared
            .blocking("read-provider-secret", move || {
                match keys.get_provider_key(&alias) {
                    Ok(secret) => Ok(secret),
                    Err(error) if error.kind() == key_store::ErrorKind::NotFound => {
                        Err(master_runtime_err!(
                            MissingActiveSecret,
                            "active profile secret is missing",
                            error
                        ))
                    }
                    Err(error) => Err(Error::key_store(error, "provider secret not read")),
                }
            })
            .await
    }

    fn remember(&self, profile: ProfileId, revision: Revision, provider: Arc<dyn ModelProvider>) {
        let bound = self.shared.config.parts().provider_cache;
        let mut cache = self.lock();
        cache.order.retain(|cached| *cached != profile);
        while cache.order.len() >= bound {
            if let Some(evicted) = cache.order.pop_front() {
                cache.built.remove(&evicted);
            }
        }
        cache.order.push_back(profile);
        cache.built.insert(profile, (revision, provider));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Splits a known window between input and reply.
///
/// The reply gets the profile's limit, or without one a share of the window; it may
/// still use whatever the input leaves free. The input tokens calibrate the budget once
/// usage is known. A zero budget is intentional: the current turn is kept whole anyway.
fn context_budget(params: ProfileParams) -> ContextBudget {
    let limit = params.max_output_tokens.map(|tokens| tokens.get());
    let budget = match params.context_window {
        Some(window) => {
            let source = window_source(window.source);
            let window = u64::from(window.tokens.get());
            let reserve =
                limit.map_or_else(|| (window / REPLY_SHARE).min(MAX_REPLY_RESERVE), u64::from);
            let input = window.saturating_sub(reserve);
            ContextBudget::new(input.saturating_mul(ASSUMED_BYTES_PER_TOKEN))
                .with_max_input_tokens(input)
                .with_window(window, source)
        }
        None => ContextBudget::default(),
    };
    match limit {
        Some(limit) => budget.with_reply_limit(limit),
        None => budget,
    }
}

const fn window_source(source: catalog::WindowSource) -> WindowSource {
    match source {
        catalog::WindowSource::User => WindowSource::User,
        catalog::WindowSource::Catalogue => WindowSource::Catalogue,
        catalog::WindowSource::Server => WindowSource::Server,
    }
}

impl ModelResolver for Resolver {
    fn resolve(
        &self,
        profile: Option<ProfileId>,
    ) -> BoxFuture<'_, Result<Option<ResolvedModel>, session_runtime::Error>> {
        Box::pin(async move {
            self.resolve_profile(profile).await.map_err(|source| {
                error_base::translate(
                    source,
                    session_runtime::ErrorKind::Port,
                    "model resolution failed",
                )
            })
        })
    }

    /// Tells a removed profile, a missing key and a broken profile apart from a failure.
    fn resolve_named<'a>(
        &'a self,
        model: &'a ModelChoice,
    ) -> BoxFuture<'a, Result<NamedModel, session_runtime::Error>> {
        Box::pin(async move {
            let named = match self.resolve_profile(Some(model.profile_id)).await {
                Ok(Some(found)) => Ok(NamedModel::of(model, Some(found))),
                Ok(None) => self
                    .unusable(model.profile_id)
                    .await
                    .map(NamedModel::Unusable),
                Err(error) if error.kind() == ErrorKind::MissingActiveSecret => {
                    Ok(NamedModel::Unusable(ModelUnusable::SecretMissing))
                }
                Err(error) => Err(error),
            };
            named.map_err(|source| {
                error_base::translate(
                    source,
                    session_runtime::ErrorKind::Port,
                    "model resolution failed",
                )
            })
        })
    }

    /// The master's title profile when set and usable, else the session default.
    fn resolve_title(
        &self,
        session_default: Option<ProfileId>,
    ) -> BoxFuture<'_, Result<Option<ResolvedModel>, session_runtime::Error>> {
        Box::pin(async move {
            let resolved = async {
                let shared = &self.shared;
                let title = shared
                    .call(shared.store().load_master(), "master read failed")
                    .await?
                    .and_then(|master| master.parts().title_profile);
                if let Some(title) = title
                    && let Some(resolved) = self.resolve_profile(Some(title)).await?
                {
                    return Ok(Some(resolved));
                }
                self.resolve_profile(session_default).await
            };
            resolved.await.map_err(|source: Error| {
                error_base::translate(
                    source,
                    session_runtime::ErrorKind::Port,
                    "title model resolution failed",
                )
            })
        })
    }
}

fn is_not_found(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::NotFound { .. }
        }
    )
}
