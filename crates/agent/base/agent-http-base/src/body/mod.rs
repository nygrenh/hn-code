//! Size-bounded response body reads.
use crate::prelude::*;

use futures_util::StreamExt;
use reqwest::Response;

/// Reads the whole body of `response`, failing once it exceeds `limit` bytes.
///
/// A declared `Content-Length` above the limit fails before any read. The
/// function sets no deadline; wrap it in [`crate::until_cancelled`] or a
/// caller-owned timeout. Dropping the future closes the connection.
///
/// # Errors
///
/// - [`ErrorKind::BodyTooLarge`] when the body exceeds `limit`; no further
///   bytes are read and the partial body is discarded.
/// - [`ErrorKind::Timeout`] or [`ErrorKind::Transport`] when the connection
///   fails mid-body.
pub async fn read_bounded_body(response: Response, limit: usize) -> Result<Vec<u8>, Error> {
    if response
        .content_length()
        .is_some_and(|length| usize::try_from(length).map_or(true, |length| length > limit))
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(Error::from)?;
        if chunk.len() > limit.saturating_sub(body.len()) {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn too_large() -> Error {
    agent_http_err!(BodyTooLarge, "provider response body is too large")
}
