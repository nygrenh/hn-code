//! Classifies OpenRouter failures.
//!
//! Provider text is untrusted: it never enters an error message or kind, and
//! travels only as a sanitised [`ProviderDetail`] source for quoting.
use crate::prelude::*;

use crate::wire::stream::{ErrorEnvelope, WireError};
use agent::ProviderDetail;
use agent_http_base::{HttpFailure, reqwest::StatusCode};
use json_base::serde_json::{self, Value};
use std::time::Duration;

const CONTEXT_CODE: &str = "context_length_exceeded";
const CONTEXT_MESSAGE: &str = "context length";
const MODERATION_KEYS: [&str; 2] = ["reasons", "flagged_input"];
const INELIGIBILITY_KEY: &str = "ineligibility_reasons";
const TRAINING_REASON: &str = "free-model-training";
// Older routing refusals carry no metadata; only their wording identifies them.
const POLICY_MESSAGES: [&str; 2] = ["data policy", "guardrail"];

/// Builds an error with the optional detail as its source.
macro_rules! with_detail {
    ($detail:expr, $($error:tt)+) => {
        match $detail {
            Some(detail) => agent_openrouter_err!($($error)+, detail),
            None => agent_openrouter_err!($($error)+),
        }
    };
}

/// Classifies a non-success HTTP response by status and error body.
pub(crate) fn status_error(
    status: StatusCode,
    retry_after: Option<Duration>,
    body: &[u8],
) -> Error {
    let envelope: Option<ErrorEnvelope> = serde_json::from_slice(body).ok();
    match envelope.and_then(|envelope| envelope.error) {
        Some(wire) => classify(status, retry_after, Some(&wire), wire_detail(&wire)),
        None => classify(status, retry_after, None, body_detail(body)),
    }
}

/// Classifies the top-level error object of a stream chunk.
pub(crate) fn in_stream_error(error: &WireError) -> Error {
    let status = match &error.code {
        Some(Value::Number(code)) => code
            .as_u64()
            .and_then(|code| u16::try_from(code).ok())
            .and_then(|code| StatusCode::from_u16(code).ok()),
        _ => None,
    };
    let detail = wire_detail(error);
    match status {
        Some(status) if !status.is_success() => classify(status, None, Some(error), detail),
        _ if is_context_error(error) => context_error(detail),
        _ => with_detail!(detail, Unavailable, "provider reported a stream failure"),
    }
}

fn classify(
    status: StatusCode,
    retry_after: Option<Duration>,
    wire: Option<&WireError>,
    detail: Option<ProviderDetail>,
) -> Error {
    if status.is_client_error() && wire.is_some_and(is_context_error) {
        return context_error(detail);
    }
    if status.is_client_error()
        && let Some(refusal) = wire.and_then(routing_refusal)
    {
        return with_detail!(detail, ModelUnavailable, refusal.message());
    }
    if status == StatusCode::NOT_FOUND {
        return with_detail!(
            detail,
            ModelUnavailable,
            "the provider does not offer this model; check the model name or pick another model"
        );
    }
    match HttpFailure::classify(status) {
        HttpFailure::Unauthorized => {
            with_detail!(detail, Authentication, "provider authentication failed")
        }
        HttpFailure::PaymentRequired => {
            with_detail!(detail, Billing, "provider account has insufficient credits")
        }
        HttpFailure::Forbidden if wire.is_some_and(is_moderation) => {
            with_detail!(
                detail,
                InvalidRequest,
                "provider moderation refused the request"
            )
        }
        HttpFailure::Forbidden => {
            with_detail!(detail, Authentication, "provider denied permission")
        }
        HttpFailure::Timeout => with_detail!(detail, Timeout, "provider timed out"),
        HttpFailure::PayloadTooLarge => context_error(detail),
        HttpFailure::RateLimited => {
            with_detail!(
                detail,
                RateLimited { retry_after },
                "provider rate limit exceeded"
            )
        }
        HttpFailure::InvalidRequest => {
            with_detail!(detail, InvalidRequest, "provider rejected the request")
        }
        HttpFailure::Unavailable => with_detail!(detail, Unavailable, "provider is unavailable"),
        HttpFailure::UnexpectedStatus => {
            with_detail!(
                detail,
                InvalidResponse,
                "provider sent an unexpected status"
            )
        }
    }
}

/// Why routing left no endpoint for the model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Refusal {
    /// The account's privacy setting excludes free models that train on prompts.
    FreeModelTraining,
    /// Account settings or the profile's provider routing exclude every endpoint.
    NoAllowedEndpoint,
}

impl Refusal {
    const fn message(self) -> &'static str {
        match self {
            Self::FreeModelTraining => {
                "the account's OpenRouter privacy settings allow no endpoint for this model; \
                 change them at openrouter.ai/settings/privacy or pick another model"
            }
            Self::NoAllowedEndpoint => {
                "the account's OpenRouter settings and the profile's provider routing allow no \
                 endpoint for this model; relax them or pick another model"
            }
        }
    }
}

/// Reads `metadata.ineligibility_reasons[].reason`, else the refusal's wording.
fn routing_refusal(error: &WireError) -> Option<Refusal> {
    let reasons = error
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get(INELIGIBILITY_KEY))
        .and_then(Value::as_array);
    if let Some(reasons) = reasons {
        let training = reasons.iter().any(|entry| {
            entry
                .get("reason")
                .and_then(Value::as_str)
                .is_some_and(|reason| reason.starts_with(TRAINING_REASON))
        });
        return Some(if training {
            Refusal::FreeModelTraining
        } else {
            Refusal::NoAllowedEndpoint
        });
    }
    let message = error.message.as_deref()?.to_ascii_lowercase();
    POLICY_MESSAGES
        .iter()
        .any(|phrase| message.contains(phrase))
        .then_some(Refusal::NoAllowedEndpoint)
}

/// The error's message, with the upstream provider's raw text when routed.
fn wire_detail(error: &WireError) -> Option<ProviderDetail> {
    let metadata = error.metadata.as_ref();
    let upstream = metadata
        .and_then(|metadata| metadata.get("raw"))
        .and_then(Value::as_str);
    let provider = metadata
        .and_then(|metadata| metadata.get("provider_name"))
        .and_then(Value::as_str);
    let text = match (error.message.as_deref(), upstream) {
        (Some(message), Some(raw)) => {
            format!("{message} ({}: {raw})", provider.unwrap_or("upstream"))
        }
        (Some(message), None) => message.to_owned(),
        (None, Some(raw)) => raw.to_owned(),
        (None, None) => return None,
    };
    ProviderDetail::sanitised(&text)
}

/// A body that is not OpenRouter's error envelope, as text.
fn body_detail(body: &[u8]) -> Option<ProviderDetail> {
    ProviderDetail::sanitised(&String::from_utf8_lossy(body))
}

fn is_context_error(error: &WireError) -> bool {
    let code = error.code.as_ref().and_then(Value::as_str);
    code == Some(CONTEXT_CODE)
        || error
            .message
            .as_deref()
            .is_some_and(|message| message.to_ascii_lowercase().contains(CONTEXT_MESSAGE))
}

fn is_moderation(error: &WireError) -> bool {
    error.metadata.as_ref().is_some_and(|metadata| {
        MODERATION_KEYS
            .iter()
            .any(|key| metadata.get(key).is_some())
    })
}

fn context_error(detail: Option<ProviderDetail>) -> Error {
    with_detail!(detail, ContextTooLarge, "request exceeds the model context")
}
