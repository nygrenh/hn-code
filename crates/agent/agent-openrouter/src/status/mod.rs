//! Classifies OpenRouter failures. Provider text never enters an error message.
use crate::prelude::*;

use crate::wire::stream::{ErrorEnvelope, WireError};
use agent_http_base::{HttpFailure, reqwest::StatusCode};
use json_base::serde_json::{self, Value};
use std::time::Duration;

const CONTEXT_CODE: &str = "context_length_exceeded";
const CONTEXT_MESSAGE: &str = "context length";
const MODERATION_KEYS: [&str; 2] = ["reasons", "flagged_input"];

/// Classifies a non-success HTTP response by status and error body.
pub(crate) fn status_error(
    status: StatusCode,
    retry_after: Option<Duration>,
    body: &[u8],
) -> Error {
    let envelope: Option<ErrorEnvelope> = serde_json::from_slice(body).ok();
    let wire = envelope.and_then(|envelope| envelope.error);
    classify(status, retry_after, wire.as_ref())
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
    match status {
        Some(status) if !status.is_success() => classify(status, None, Some(error)),
        _ if is_context_error(error) => context_error(),
        _ => agent_openrouter_err!(Unavailable, "provider reported a stream failure"),
    }
}

fn classify(status: StatusCode, retry_after: Option<Duration>, wire: Option<&WireError>) -> Error {
    if status.is_client_error() && wire.is_some_and(is_context_error) {
        return context_error();
    }
    match HttpFailure::classify(status) {
        HttpFailure::Unauthorized => {
            agent_openrouter_err!(Authentication, "provider authentication failed")
        }
        HttpFailure::PaymentRequired => {
            agent_openrouter_err!(Billing, "provider account has insufficient credits")
        }
        HttpFailure::Forbidden if wire.is_some_and(is_moderation) => {
            agent_openrouter_err!(InvalidRequest, "provider moderation refused the request")
        }
        HttpFailure::Forbidden => {
            agent_openrouter_err!(Authentication, "provider denied permission")
        }
        HttpFailure::Timeout => agent_openrouter_err!(Timeout, "provider timed out"),
        HttpFailure::PayloadTooLarge => context_error(),
        HttpFailure::RateLimited => {
            agent_openrouter_err!(RateLimited { retry_after }, "provider rate limit exceeded")
        }
        HttpFailure::InvalidRequest => {
            agent_openrouter_err!(InvalidRequest, "provider rejected the request")
        }
        HttpFailure::Unavailable => agent_openrouter_err!(Unavailable, "provider is unavailable"),
        HttpFailure::UnexpectedStatus => {
            agent_openrouter_err!(InvalidResponse, "provider sent an unexpected status")
        }
    }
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

fn context_error() -> Error {
    agent_openrouter_err!(ContextTooLarge, "request exceeds the model context")
}
