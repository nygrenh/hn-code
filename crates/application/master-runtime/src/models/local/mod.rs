//! A read-only probe of a saved profile's local endpoint.
use crate::prelude::*;

use std::{future::Future, time::Duration};

use agent::{LocalModel, re_exports::CancellationToken};
use catalog::{BaseUrl, ModelName, ProviderKind, Revision};
use id_base::ProfileId;

use super::Resolver;

// A loopback check should resolve within the interactive request budget.
const LOCAL_MODEL_CHECK_MAX: Duration = Duration::from_secs(5);

/// What a local profile check observed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LocalModelsStatus {
    /// The provider returned the models it serves.
    Listed(Vec<LocalModel>),
    /// This profile does not have a supported local model listing.
    Unsupported,
    /// The endpoint refused the configured credentials.
    AuthenticationFailed,
    /// The connection or provider was unavailable.
    Unavailable,
    /// The provider returned an unusable model list.
    InvalidResponse,
    /// The provider failed to respond by the catalogue deadline.
    TimedOut,
    /// The provider asked the caller to slow down.
    RateLimited,
}

/// Model discovery for the saved profile as read when the request started.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalModelsReport {
    configured_model: ModelName,
    profile_revision: Revision,
    status: LocalModelsStatus,
}

impl LocalModelsReport {
    /// Returns the configured model, its profile revision and the outcome.
    #[must_use]
    pub fn into_parts(self) -> (ModelName, Revision, LocalModelsStatus) {
        (self.configured_model, self.profile_revision, self.status)
    }
}

impl Resolver {
    pub(crate) async fn list_local_models(
        &self,
        profile_id: ProfileId,
    ) -> Result<LocalModelsReport, Error> {
        let profile = self
            .shared
            .call(
                self.shared.store().get_profile(profile_id),
                "profile read failed",
            )
            .await?;
        let parts = profile.parts();
        let provider = if parts.provider.kind() == ProviderKind::OpenAi && parts.base_url.is_some()
        {
            self.provider(&profile).await?
        } else {
            None
        };
        let status = match provider {
            Some(provider) => {
                self.observe_probe(provider.local_models(CancellationToken::new()))
                    .await?
            }
            None => LocalModelsStatus::Unsupported,
        };
        Ok(LocalModelsReport {
            configured_model: parts.model.clone(),
            profile_revision: parts.revision,
            status,
        })
    }

    pub(crate) async fn probe_local_models(
        &self,
        base_url: &BaseUrl,
        api_key: Option<&str>,
    ) -> Result<LocalModelsStatus, Error> {
        let probe = self.shared.ports.providers.probe_local_models(
            base_url,
            api_key,
            CancellationToken::new(),
        );
        self.observe_probe(probe).await
    }

    async fn observe_probe(
        &self,
        probe: impl Future<Output = Result<Option<Vec<LocalModel>>, agent::Error>>,
    ) -> Result<LocalModelsStatus, Error> {
        let timeout = self
            .shared
            .config
            .parts()
            .catalog_fetch_timeout
            .min(LOCAL_MODEL_CHECK_MAX);
        match tokio::time::timeout(timeout, probe).await {
            Ok(Ok(Some(models))) => Ok(LocalModelsStatus::Listed(models)),
            Ok(Ok(None)) => Ok(LocalModelsStatus::Unsupported),
            Ok(Err(error)) => probe_failure(error),
            Err(_elapsed) => Ok(LocalModelsStatus::TimedOut),
        }
    }
}

fn probe_failure(error: agent::Error) -> Result<LocalModelsStatus, Error> {
    Ok(match error.kind() {
        agent::ErrorKind::Authentication => LocalModelsStatus::AuthenticationFailed,
        agent::ErrorKind::Transport | agent::ErrorKind::Unavailable => {
            LocalModelsStatus::Unavailable
        }
        agent::ErrorKind::InvalidResponse | agent::ErrorKind::InvalidRequest => {
            LocalModelsStatus::InvalidResponse
        }
        agent::ErrorKind::Timeout => LocalModelsStatus::TimedOut,
        agent::ErrorKind::RateLimited { .. } => LocalModelsStatus::RateLimited,
        _ => {
            return Err(master_runtime_err!(
                Provider,
                "local model check failed",
                error
            ));
        }
    })
}
