//! The model catalogue source over `GET /models`.
use crate::prelude::*;

use crate::{
    config::{DEFAULT_BASE_URL, endpoint_url, validate_base_url},
    errors::to_agent_error,
    provider::{TITLE, TITLE_HEADER, build_client},
    status::status_error,
    wire::catalog::{ModelsEnvelope, WireModel},
};
use agent::{ModelCatalog, ModelCatalogSource, ModelDescriptor};
use agent_http_base::{
    read_bounded_body,
    reqwest::{Client, header},
    retry_after, until_cancelled,
};
use base::BoxFuture;
use json_base::serde_json;
use observe_base::tracing::debug;
use runtime_base::CancellationToken;
use std::{collections::HashSet, fmt, sync::Arc};

/// Largest accepted catalogue response body, in bytes.
pub const MAX_CATALOG_BODY_BYTES: usize = 16 * 1024 * 1024;

const MODELS_PATH: &str = "models?output_modalities=text";

/// Lists OpenRouter's text-output models.
///
/// The request is unauthenticated, so no key leaves the key store. The body
/// is bounded by [`MAX_CATALOG_BODY_BYTES`], redirects are not followed and
/// failures are not retried. A malformed or duplicate entry is skipped and
/// counted in [`ModelCatalog::skipped`]; a malformed envelope fails the fetch.
pub struct OpenRouterCatalog {
    models_url: String,
    client: Client,
}

impl OpenRouterCatalog {
    /// Builds a source for `base_url`, or [`DEFAULT_BASE_URL`] when `None`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] for an invalid base URL (see
    /// [`OpenRouterConfig::with_base_url`]) and [`ErrorKind::ClientBuild`] if
    /// the HTTP client cannot be constructed. No request is made.
    pub fn try_new(base_url: Option<&str>) -> Result<Self, Error> {
        let base_url = base_url.unwrap_or(DEFAULT_BASE_URL);
        validate_base_url(base_url)?;
        Ok(Self {
            models_url: endpoint_url(base_url, MODELS_PATH),
            client: build_client()?,
        })
    }

    async fn fetch_catalog(&self, cancel: &CancellationToken) -> Result<ModelCatalog, Error> {
        let send = self
            .client
            .get(&self.models_url)
            .header(header::ACCEPT, "application/json")
            .header(TITLE_HEADER, TITLE)
            .send();
        let response = until_cancelled(cancel, send)
            .await?
            .map_err(agent_http_base::Error::from)?;
        let status = response.status();
        if !status.is_success() {
            return Err(status_error(status, retry_after(response.headers()), &[]));
        }
        let body =
            until_cancelled(cancel, read_bounded_body(response, MAX_CATALOG_BODY_BYTES)).await??;
        parse_catalog(&body)
    }
}

impl fmt::Debug for OpenRouterCatalog {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenRouterCatalog")
            .field("models_url", &self.models_url)
            .finish_non_exhaustive()
    }
}

impl ModelCatalogSource for OpenRouterCatalog {
    fn fetch(
        &self,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<ModelCatalog, agent::Error>> {
        Box::pin(async move { self.fetch_catalog(&cancel).await.map_err(to_agent_error) })
    }
}

/// Constructs an [`Arc`] suitable for injection as a catalogue source.
///
/// # Errors
///
/// As [`OpenRouterCatalog::try_new`].
pub fn model_catalog_source(base_url: Option<&str>) -> Result<Arc<dyn ModelCatalogSource>, Error> {
    Ok(Arc::new(OpenRouterCatalog::try_new(base_url)?))
}

/// Parses a `GET /models` body, skipping malformed and duplicate entries.
pub(crate) fn parse_catalog(body: &[u8]) -> Result<ModelCatalog, Error> {
    let envelope: ModelsEnvelope = serde_json::from_slice(body).map_err(|error| {
        agent_openrouter_err!(InvalidResponse, "provider catalogue is malformed", error)
    })?;
    let mut models: Vec<ModelDescriptor> = Vec::new();
    let mut ids = HashSet::new();
    let mut skipped: u32 = 0;
    for raw in envelope.data {
        let parsed = serde_json::from_str::<WireModel>(raw.get())
            .map_err(|error| {
                agent_openrouter_err!(InvalidResponse, "catalogue model entry is malformed", error)
            })
            .and_then(ModelDescriptor::try_from);
        match parsed {
            Ok(model) if ids.insert(model.id.clone()) => models.push(model),
            Ok(_) => skipped = skipped.saturating_add(1),
            Err(error) => {
                debug!(reason = error.message(), "skipping catalogue entry");
                skipped = skipped.saturating_add(1);
            }
        }
    }
    ModelCatalog::try_new(models, skipped).map_err(|error| {
        agent_openrouter_err!(InvalidResponse, "provider catalogue is invalid", error)
    })
}
