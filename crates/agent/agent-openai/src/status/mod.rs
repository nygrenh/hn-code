//! Classifies provider failures. Provider text never enters an error message.
use crate::prelude::*;

use crate::wire::{ErrorEnvelope, WireError};
use json_base::serde_json::{self, Value};
use reqwest::StatusCode;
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

/// Parses a `Retry-After` value in seconds; HTTP dates are not worth honouring.
pub(crate) fn parse_retry_after(value: &str) -> Option<Duration> {
    value.trim().parse().ok().map(Duration::from_secs)
}

fn classify_status(status: StatusCode, retry_after: Option<Duration>) -> Error {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::PAYMENT_REQUIRED | StatusCode::FORBIDDEN => {
            agent_openai_err!(Authentication, "provider authentication failed")
        }
        StatusCode::TOO_MANY_REQUESTS => {
            agent_openai_err!(RateLimited { retry_after }, "provider rate limit exceeded")
        }
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => {
            agent_openai_err!(Timeout, "provider timed out")
        }
        StatusCode::PAYLOAD_TOO_LARGE => context_error(),
        status if status.is_client_error() => {
            agent_openai_err!(InvalidRequest, "provider rejected the request")
        }
        status if status.is_server_error() => {
            agent_openai_err!(Unavailable, "provider is unavailable")
        }
        _ => agent_openai_err!(InvalidResponse, "provider sent an unexpected status"),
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
