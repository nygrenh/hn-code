use crate::prelude::*;

use agent_http_base::{
    read_bounded_body,
    reqwest::{Client, Url, header},
    retry_after,
};
use runtime_base::CancellationToken;
use serde::Deserialize;
use std::net::IpAddr;

const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;
const MAX_MODELS_BODY_BYTES: usize = 64 * 1024;

/// A prevalidated `/v1/models` endpoint for a literal loopback IP host.
pub(super) struct LocalModelsEndpoint {
    url: Url,
}

impl LocalModelsEndpoint {
    /// Returns `None` for domains and non-loopback IPs. No hostname is resolved.
    pub(super) fn parse(base_url: &str) -> Option<Self> {
        let parsed = Url::parse(base_url).ok()?;
        if !is_loopback(&parsed) {
            return None;
        }
        let base = base_url.trim_end_matches('/');
        let endpoint = if base.ends_with("/v1") {
            format!("{base}/models")
        } else {
            format!("{base}/v1/models")
        };
        Some(Self {
            url: Url::parse(&endpoint).ok()?,
        })
    }

    fn for_probe(base_url: &str) -> Option<Self> {
        let mut url = crate::config::parse_base_url(base_url).ok()?;
        if !is_loopback(&url) || !matches!(url.path(), "" | "/" | "/v1" | "/v1/") {
            return None;
        }
        url.set_path("/v1/models");
        Some(Self { url })
    }
}

fn is_loopback(url: &Url) -> bool {
    url.host_str()
        .and_then(parse_ip_literal)
        .is_some_and(|address| address.is_loopback())
}

/// Reads the model list at an unsaved local OpenAI-compatible endpoint.
///
/// Only IP-literal loopback HTTP(S) addresses with the root or standard API
/// base path are accepted. A key, if given, is sent only to that endpoint.
/// The request is bounded, bypasses proxy settings and never follows redirects.
///
/// # Errors
/// Returns a semantic provider error on authentication, I/O or invalid response.
/// An unsupported address returns `Ok(None)` without I/O.
///
/// # Deadlines and cancellation
/// The caller owns the deadline. The token cancels the request and dropping the
/// future closes it. No task is spawned and no state is written.
///
/// # Panics
/// Does not panic.
pub async fn probe_local_models(
    base_url: &str,
    api_key: Option<&str>,
    cancel: CancellationToken,
) -> Result<Option<Vec<agent::LocalModel>>, agent::Error> {
    let Some(endpoint) = LocalModelsEndpoint::for_probe(base_url) else {
        return Ok(None);
    };
    if let Some(key) = api_key {
        crate::config::validate_api_key(key).map_err(|error| {
            super::translate_error(agent_openai_err!(
                Authentication,
                "api key is invalid",
                error
            ))
        })?;
    }
    let client = super::http_client(true).map_err(super::translate_error)?;
    fetch(&endpoint, &client, api_key, cancel)
        .await
        .map(Some)
        .map_err(super::translate_error)
}

fn parse_ip_literal(host: &str) -> Option<IpAddr> {
    host.parse().ok().or_else(|| {
        host.strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .and_then(|host| host.parse().ok())
    })
}

#[derive(Deserialize)]
struct ModelList {
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    id: String,
    #[serde(default)]
    max_model_len: Option<u32>,
}

/// Fetches, bounds, and validates the local model list.
pub(super) async fn fetch(
    endpoint: &LocalModelsEndpoint,
    client: &Client,
    api_key: Option<&str>,
    cancel: CancellationToken,
) -> Result<Vec<agent::LocalModel>, Error> {
    let request = client
        .get(endpoint.url.clone())
        .header(header::ACCEPT, "application/json");
    let request = super::with_key(request, api_key);
    let response = agent_http_base::until_cancelled(&cancel, request.send())
        .await
        .map_err(super::http_error)?
        .map_err(request_error)?;
    let status = response.status();
    if !status.is_success() {
        if status == agent_http_base::reqwest::StatusCode::NOT_FOUND {
            return Err(agent_openai_err!(
                InvalidResponse,
                "local model discovery endpoint is unavailable"
            ));
        }
        let retry_after = retry_after(response.headers());
        let body = agent_http_base::until_cancelled(
            &cancel,
            read_bounded_body(response, MAX_ERROR_BODY_BYTES),
        )
        .await
        .map_err(super::http_error)?
        .unwrap_or_default();
        return Err(crate::status::status_error(status, retry_after, &body));
    }
    let body = agent_http_base::until_cancelled(
        &cancel,
        read_bounded_body(response, MAX_MODELS_BODY_BYTES),
    )
    .await
    .map_err(super::http_error)?
    .map_err(super::http_error)?;
    if cancel.is_cancelled() {
        return Err(agent_openai_err!(
            Cancelled,
            "provider model discovery was cancelled"
        ));
    }
    parse_models(&body)
}

fn request_error(error: agent_http_base::reqwest::Error) -> Error {
    super::http_error(agent_http_base::Error::from(error))
}

fn parse_models(body: &[u8]) -> Result<Vec<agent::LocalModel>, Error> {
    let response: ModelList = json_base::serde_json::from_slice(body).map_err(|error| {
        agent_openai_err!(
            InvalidResponse,
            "provider sent an invalid model list",
            error
        )
    })?;
    if response.data.len() > agent::MAX_LOCAL_MODELS {
        return Err(agent_openai_err!(
            InvalidResponse,
            "provider model list exceeds the local model bound"
        ));
    }
    let mut ids = std::collections::HashSet::with_capacity(response.data.len());
    response
        .data
        .into_iter()
        .map(|entry| {
            let id = agent::CatalogModelId::try_new(entry.id).map_err(|source| {
                agent_openai_err!(InvalidResponse, "provider model id is invalid", source)
            })?;
            if !ids.insert(id.clone()) {
                return Err(agent_openai_err!(
                    InvalidResponse,
                    "provider model list contains a duplicate id"
                ));
            }
            agent::LocalModel::try_new(id, entry.max_model_len).map_err(|source| {
                agent_openai_err!(InvalidResponse, "provider model is invalid", source)
            })
        })
        .collect()
}

/// Exercises the private model-list parser from the fuzz-only adapter surface.
#[cfg(feature = "fuzzing")]
pub(super) fn fuzz_parse_models(body: &[u8]) {
    let _result = parse_models(body);
}

#[cfg(test)]
mod tests;
