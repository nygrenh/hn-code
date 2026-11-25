//! Classifies provider failures. Provider text never enters an error message.
use crate::prelude::*;

use crate::wire::{ErrorEnvelope, WireError};
use agent_http_base::{HttpFailure, reqwest::StatusCode};
use json_base::serde_json::{self, Value};
use std::time::Duration;

const CONTEXT_CODE: &str = "context_length_exceeded";
const CONTEXT_MESSAGE: &str = "maximum context length";

/// Classifies a non-success HTTP response.
pub(crate) fn status_error(
    status: StatusCode,
    retry_after: Option<Duration>,
    body: &[u8],
) -> Error {
    let envelope: Option<ErrorEnvelope> = serde_json::from_slice(body).ok();
    let wire = envelope.and_then(|envelope| envelope.error);
    if status.is_client_error() && wire.as_ref().is_some_and(is_context_error) {
        return context_error();
    }
    classify_status(status, retry_after)
}

/// Classifies an error object sent inside a successful stream.
pub(crate) fn in_stream_error(error: &WireError) -> Error {
    if is_context_error(error) {
        return context_error();
    }
    let status = match &error.code {
        Some(Value::Number(code)) => code
            .as_u64()
            .and_then(|code| u16::try_from(code).ok())
            .and_then(|code| StatusCode::from_u16(code).ok()),
        _ => None,
    };
    if let Some(status) = status {
        return classify_status(status, None);
    }
    let code = error.code.as_ref().and_then(Value::as_str);
    match (code, error.kind.as_deref()) {
        (Some("invalid_api_key"), _) | (_, Some("authentication_error")) => {
            agent_openai_err!(Authentication, "provider authentication failed")
        }
        (Some("rate_limit_exceeded"), _) | (_, Some("rate_limit_error")) => {
            agent_openai_err!(
                RateLimited { retry_after: None },
                "provider rate limit exceeded"
            )
        }
        (_, Some("invalid_request_error")) => {
            agent_openai_err!(InvalidRequest, "provider rejected the request")
        }
        _ => agent_openai_err!(Unavailable, "provider reported a stream failure"),
    }
}

/// Maps a shared HTTP-layer failure into this crate's kinds, keeping its source.
pub(crate) fn http_error(error: agent_http_base::Error) -> Error {
    use agent_http_base::ErrorKind as Http;
    let kind = match error.kind() {
        Http::EventTooLarge | Http::InvalidUtf8 | Http::BodyTooLarge => ErrorKind::InvalidResponse,
        Http::Timeout => ErrorKind::Timeout,
        Http::Transport => ErrorKind::Transport,
        Http::Cancelled => ErrorKind::Cancelled,
        Http::InvalidRequest => ErrorKind::Internal,
    };
    let message = error.message().to_owned();
    error_base::translate(error, kind, message)
}

fn classify_status(status: StatusCode, retry_after: Option<Duration>) -> Error {
    match HttpFailure::classify(status) {
        HttpFailure::Unauthorized | HttpFailure::Forbidden => {
            agent_openai_err!(Authentication, "provider authentication failed")
        }
        HttpFailure::PaymentRequired => {
            agent_openai_err!(Billing, "provider account cannot pay for the request")
        }
        HttpFailure::RateLimited => {
            agent_openai_err!(RateLimited { retry_after }, "provider rate limit exceeded")
        }
        HttpFailure::Timeout => agent_openai_err!(Timeout, "provider timed out"),
        HttpFailure::PayloadTooLarge => context_error(),
        HttpFailure::InvalidRequest => {
            agent_openai_err!(InvalidRequest, "provider rejected the request")
        }
        HttpFailure::Unavailable => agent_openai_err!(Unavailable, "provider is unavailable"),
        HttpFailure::UnexpectedStatus => {
            agent_openai_err!(InvalidResponse, "provider sent an unexpected status")
        }
    }
}

fn is_context_error(error: &WireError) -> bool {
    let code = error.code.as_ref().and_then(Value::as_str);
    code == Some(CONTEXT_CODE)
        || error
            .message
            .as_deref()
            .is_some_and(|message| message.contains(CONTEXT_MESSAGE))
}

fn context_error() -> Error {
    agent_openai_err!(ContextTooLarge, "request exceeds the model context")
}
