//! Shared HTTP plumbing for hn-code's model-provider adapters.
//!
//! - [`SseDecoder`]: bounded server-sent-events framing over byte chunks.
//! - [`read_bounded_body`]: reads a response body up to a byte limit.
//! - [`until_cancelled`]: races a future against a [`CancellationToken`].
//! - [`HttpFailure`] and [`retry_after`]: status classification that each
//!   adapter maps into its own error kinds.
//!
//! The crate knows no provider wire format and no `agent` types. It owns the
//! adapters' `reqwest` dependency; [`reqwest`] is the supported subset.
//!
//! [`CancellationToken`]: runtime_base::CancellationToken
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    agent_http_err {
        EventTooLarge,
        InvalidUtf8,
        BodyTooLarge,
        InvalidRequest,
        Timeout,
        Transport,
        Cancelled
    }
);

pub use body::read_bounded_body;
pub use cancel::until_cancelled;
pub use classify::{HttpFailure, parse_retry_after, retry_after};
pub use sse::{MAX_SSE_EVENT_BYTES, SseDecoder};

/// Upstream `reqwest` items the adapters use; adding one is an API decision.
pub mod reqwest {
    pub use ::reqwest::{
        Client, Error, RequestBuilder, Response, StatusCode, Url, header, redirect, retry,
    };
}

mod body;
mod cancel;
mod classify;
mod sse;

#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzz_support;

pub mod prelude;

pub mod re_exports;
