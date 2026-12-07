//! Classifies provider failures.
//!
//! Provider text is untrusted: it never enters an error message or kind, and
//! travels only as a sanitised [`ProviderDetail`] source for quoting.
use crate::prelude::*;

use crate::wire::{ErrorEnvelope, WireError};
use agent::ProviderDetail;
use agent_http_base::{HttpFailure, reqwest::StatusCode};
use json_base::serde_json::{self, Value};
use std::time::Duration;

const CONTEXT_CODE: &str = "context_length_exceeded";
const CONTEXT_MESSAGE: &str = "maximum context length";
const MODEL_NOT_FOUND_CODE: &str = "model_not_found";

/// Builds an error with the optional detail as its source.
macro_rules! with_detail {
    ($detail:expr, $($error:tt)+) => {
        match $detail {
            Some(detail) => agent_openai_err!($($error)+, detail),
            None => agent_openai_err!($($error)+),
        }
    };
}

/// Classifies a non-success HTTP response.
pub(crate) fn status_error(
    status: StatusCode,
    retry_after: Option<Duration>,
    body: &[u8],
) -> Error {
    let envelope: Option<ErrorEnvelope> = serde_json::from_slice(body).ok();
    let wire = envelope.and_then(|envelope| envelope.error);
    let detail = match &wire {
        Some(wire) => wire_detail(wire),
        None => ProviderDetail::sanitised(&String::from_utf8_lossy(body)),
    };
    if status.is_client_error() && wire.as_ref().is_some_and(is_context_error) {
        return context_error(detail);
    }
    if status.is_client_error() && wire.as_ref().is_some_and(is_model_not_found) {
        return model_unavailable(detail);
    }
    classify_status(status, retry_after, detail)
}

/// Classifies an error object sent inside a successful stream.
pub(crate) fn in_stream_error(error: &WireError) -> Error {
    let detail = wire_detail(error);
    if is_context_error(error) {
        return context_error(detail);
    }
    if is_model_not_found(error) {
        return model_unavailable(detail);
    }
    let status = match &error.code {
        Some(Value::Number(code)) => code
            .as_u64()
            .and_then(|code| u16::try_from(code).ok())
            .and_then(|code| StatusCode::from_u16(code).ok()),
        _ => None,
    };
    if let Some(status) = status {
        return classify_status(status, None, detail);
    }
    let code = error.code.as_ref().and_then(Value::as_str);
    match (code, error.kind.as_deref()) {
        (Some("invalid_api_key"), _) | (_, Some("authentication_error")) => {
            with_detail!(detail, Authentication, "provider authentication failed")
        }
        (Some("rate_limit_exceeded"), _) | (_, Some("rate_limit_error")) => {
            with_detail!(
                detail,
                RateLimited { retry_after: None },
                "provider rate limit exceeded"
            )
        }
        (_, Some("invalid_request_error")) => {
            with_detail!(detail, InvalidRequest, "provider rejected the request")
        }
        _ => with_detail!(detail, Unavailable, "provider reported a stream failure"),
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

fn classify_status(
    status: StatusCode,
    retry_after: Option<Duration>,
    detail: Option<ProviderDetail>,
) -> Error {
    if status == StatusCode::NOT_FOUND {
        return model_unavailable(detail);
    }
    match HttpFailure::classify(status) {
        HttpFailure::Unauthorized | HttpFailure::Forbidden => {
            with_detail!(detail, Authentication, "provider authentication failed")
        }
        HttpFailure::PaymentRequired => {
            with_detail!(
                detail,
                Billing,
                "provider account cannot pay for the request"
            )
        }
        HttpFailure::RateLimited => {
            with_detail!(
                detail,
                RateLimited { retry_after },
                "provider rate limit exceeded"
            )
        }
        HttpFailure::Timeout => with_detail!(detail, Timeout, "provider timed out"),
        HttpFailure::PayloadTooLarge => context_error(detail),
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

fn wire_detail(error: &WireError) -> Option<ProviderDetail> {
    error.message.as_deref().and_then(ProviderDetail::sanitised)
}

fn is_model_not_found(error: &WireError) -> bool {
    error.code.as_ref().and_then(Value::as_str) == Some(MODEL_NOT_FOUND_CODE)
}

fn is_context_error(error: &WireError) -> bool {
    let code = error.code.as_ref().and_then(Value::as_str);
    code == Some(CONTEXT_CODE)
        || error
            .message
            .as_deref()
            .is_some_and(|message| message.contains(CONTEXT_MESSAGE))
}

fn context_error(detail: Option<ProviderDetail>) -> Error {
    with_detail!(detail, ContextTooLarge, "request exceeds the model context")
}

fn model_unavailable(detail: Option<ProviderDetail>) -> Error {
    with_detail!(
        detail,
        ModelUnavailable,
        "the provider does not offer this model; check the model name or pick another model"
    )
}
