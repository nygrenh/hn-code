//! Provider-neutral classification of HTTP statuses and client failures.
use crate::prelude::*;

use reqwest::{StatusCode, header::HeaderMap, header::RETRY_AFTER};
use std::time::Duration;

impl From<reqwest::Error> for Error {
    /// Classifies a client failure as timeout, unbuildable request or transport.
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            agent_http_err!(Timeout, "provider request timed out", error)
        } else if error.is_builder() {
            agent_http_err!(InvalidRequest, "provider request could not be built", error)
        } else {
            agent_http_err!(Transport, "provider connection failed", error)
        }
    }
}

/// The failure class of a non-success HTTP status.
///
/// Adapters map each class into their own error kind; body-specific
/// refinements such as context-length detection stay in the adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HttpFailure {
    /// 401: the credentials were rejected.
    Unauthorized,
    /// 402: the account cannot pay for the request.
    PaymentRequired,
    /// 403: the request was refused, for permission or policy.
    Forbidden,
    /// 408 and 504: the request or an upstream timed out.
    Timeout,
    /// 413: the request body was too large.
    PayloadTooLarge,
    /// 429: the caller is rate limited.
    RateLimited,
    /// Any other 4xx: the request was rejected.
    InvalidRequest,
    /// Any other 5xx: the service is unavailable.
    Unavailable,
    /// Not a 4xx or 5xx, for example an unfollowed redirect.
    UnexpectedStatus,
}

impl HttpFailure {
    /// Classifies `status`. A success status is [`Self::UnexpectedStatus`];
    /// callers check success first.
    pub fn classify(status: StatusCode) -> Self {
        match status {
            StatusCode::UNAUTHORIZED => Self::Unauthorized,
            StatusCode::PAYMENT_REQUIRED => Self::PaymentRequired,
            StatusCode::FORBIDDEN => Self::Forbidden,
            StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => Self::Timeout,
            StatusCode::PAYLOAD_TOO_LARGE => Self::PayloadTooLarge,
            StatusCode::TOO_MANY_REQUESTS => Self::RateLimited,
            status if status.is_client_error() => Self::InvalidRequest,
            status if status.is_server_error() => Self::Unavailable,
            _ => Self::UnexpectedStatus,
        }
    }
}

/// Parses a `Retry-After` value in seconds; HTTP dates are not worth honouring.
pub fn parse_retry_after(value: &str) -> Option<Duration> {
    value.trim().parse().ok().map(Duration::from_secs)
}

/// Reads the `Retry-After` header as [`parse_retry_after`] does.
pub fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_retry_after)
}
