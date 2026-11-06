//! Negotiated connection limits (`Welcome.limits`, `Paired.limits`).
use crate::prelude::*;

use serde::{Deserialize, Serialize};

use super::WireCodec;
use crate::types::{
    MAX_ATTACHMENTS, MAX_BLOB_CHUNK_JSON, MAX_BLOB_CHUNK_POSTCARD, MAX_INLINE_TEXT, MAX_UPLOAD,
};
use crate::validate::range;
use crate::{MAX_BODY, UNPAIRED_MAX_BODY};

/// Connection limits granted by the master (S3-2 §2.3).
///
/// Carried in JSON (`Welcome`) and in the negotiated codec (`Paired`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LimitsW {
    /// Largest body: 65 495, or 4 096 on an unpaired connection.
    pub max_body: u32,
    /// Most requests between decode and response.
    pub max_inflight: u16,
    /// Most live subscriptions.
    pub max_subscriptions: u16,
    /// Largest blob chunk for this connection's codec.
    pub max_blob_chunk: u32,
    /// Largest inline message text.
    pub max_inline_text: u32,
    /// Largest inline tool arguments.
    pub max_tool_args_inline: u32,
    /// Largest upload.
    pub max_upload: u64,
    /// Most attachments per message.
    pub max_attachments: u16,
    /// Most queued items per session.
    pub max_queue_items: u16,
    /// Granted idle timeout.
    pub idle_ms: u32,
    /// Client ping interval: `idle_ms / 3`.
    pub ping_interval_ms: u32,
}

impl LimitsW {
    /// The v10 defaults for a paired connection using `codec`.
    pub const fn paired(codec: WireCodec, idle_ms: u32) -> Self {
        Self {
            max_body: MAX_BODY as u32,
            max_inflight: 32,
            max_subscriptions: 64,
            max_blob_chunk: match codec {
                WireCodec::Postcard => MAX_BLOB_CHUNK_POSTCARD as u32,
                WireCodec::Json => MAX_BLOB_CHUNK_JSON as u32,
            },
            max_inline_text: MAX_INLINE_TEXT as u32,
            max_tool_args_inline: 16_384,
            max_upload: MAX_UPLOAD,
            max_attachments: MAX_ATTACHMENTS as u16,
            max_queue_items: 256,
            idle_ms,
            ping_interval_ms: idle_ms / 3,
        }
    }

    /// The v10 defaults for an unpaired connection (`max_body` 4 096).
    pub const fn unpaired(codec: WireCodec, idle_ms: u32) -> Self {
        let mut limits = Self::paired(codec, idle_ms);
        limits.max_body = UNPAIRED_MAX_BODY as u32;
        limits
    }
}

impl Validate for LimitsW {
    fn validate(&self) -> Result<(), Error> {
        range("limits.max_body", self.max_body as usize, 1, MAX_BODY)?;
        range(
            "limits.max_blob_chunk",
            self.max_blob_chunk as usize,
            1,
            MAX_BLOB_CHUNK_POSTCARD,
        )
    }
}
