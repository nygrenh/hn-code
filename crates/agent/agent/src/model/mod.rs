use crate::prelude::*;

use std::fmt;

const MAX_REQUEST_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;

/// A validated request sent to a model provider.
#[derive(Clone, Eq, PartialEq)]
pub struct ChatRequest {
    request_id: RequestId,
    content: String,
}

impl ChatRequest {
    /// Creates a request with validated text and a local correlation id.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `content` is empty or
    /// exceeds 64 KiB in UTF-8 bytes. Whitespace-only content is accepted.
    /// This constructor has no side effects and leaves no partially-created
    /// request on error.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new(request_id: RequestId, content: impl Into<String>) -> Result<Self, Error> {
        let content = content.into();
        validate_request_content(&content)?;

        Ok(Self {
            request_id,
            content,
        })
    }

    /// Returns the local correlation id.
    pub const fn request_id(&self) -> RequestId {
        self.request_id
    }

    /// Borrows the validated request text.
    pub fn content(&self) -> &str {
        &self.content
    }

    /// Consumes the request and returns its validated text.
    pub fn into_content(self) -> String {
        self.content
    }
}

impl fmt::Debug for ChatRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChatRequest")
            .field("request_id", &self.request_id)
            .field("content_bytes", &self.content.len())
            .finish()
    }
}

/// A validated text response returned by a model provider.
#[derive(Clone, Eq, PartialEq)]
pub struct ChatResponse {
    content: String,
}

impl ChatResponse {
    /// Creates a response with validated text.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidResponse`] when `content` is empty or
    /// exceeds 256 KiB in UTF-8 bytes. Whitespace-only content is accepted.
    /// This constructor has no side effects and leaves no partially-created
    /// response on error.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any UTF-8 string input.
    pub fn try_new(content: impl Into<String>) -> Result<Self, Error> {
        let content = content.into();
        validate_response_content(&content)?;

        Ok(Self { content })
    }

    /// Borrows the validated response text.
    pub fn content(&self) -> &str {
        &self.content
    }

    /// Consumes the response and returns its validated text.
    pub fn into_content(self) -> String {
        self.content
    }
}

impl fmt::Debug for ChatResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChatResponse")
            .field("content_bytes", &self.content.len())
            .finish()
    }
}

/// A provider-neutral asynchronous completion port.
pub trait ModelProvider: Send + Sync {
    /// Completes one request using this provider.
    ///
    /// # Errors
    ///
    /// The implementation returns a semantic [`ErrorKind`] with any
    /// available source chain preserved. This port does not prescribe how a
    /// provider maps its failures to those categories.
    ///
    /// Dropping the returned future is the cancellation boundary. Callers own
    /// the deadline and must wrap the future in their timeout policy. There
    /// is no retry or idempotency guarantee at this port, and implementations
    /// must document their concurrency behavior.
    ///
    /// Cancellation is observed at provider-defined I/O or scheduling points.
    /// Implementations must not detach work from the returned future: any
    /// task or resource created for this completion remains owned by that
    /// future until it finishes or is explicitly cleaned up. A provider may
    /// have an externally-visible request whose outcome is uncertain when
    /// cancellation races with submission; callers must not retry such a
    /// request without the provider's idempotency policy.
    ///
    /// The port itself does not persist Tau state, so cancellation leaves no
    /// local partial commit. Provider-side effects and cleanup guarantees are
    /// implementation-specific and belong in the adapter's contract.
    fn complete<'a>(
        &'a self,
        request: ChatRequest,
    ) -> base::BoxFuture<'a, Result<ChatResponse, Error>>;
}

fn validate_request_content(content: &str) -> Result<(), Error> {
    if content.is_empty() {
        return Err(agent_err!(InvalidRequest, "request content is empty"));
    }
    if content.len() > MAX_REQUEST_BYTES {
        return Err(agent_err!(InvalidRequest, "request content is too large"));
    }
    Ok(())
}

fn validate_response_content(content: &str) -> Result<(), Error> {
    if content.is_empty() {
        return Err(agent_err!(InvalidResponse, "response content is empty"));
    }
    if content.len() > MAX_RESPONSE_BYTES {
        return Err(agent_err!(InvalidResponse, "response content is too large"));
    }
    Ok(())
}
