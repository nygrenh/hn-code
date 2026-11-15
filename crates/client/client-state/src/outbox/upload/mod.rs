//! Staged upload of a long message: Begin, chunks at the acknowledged offset,
//! Finish, then the message refers to the stored blob (S3-2 §3.9, S4 R-14).
use crate::prelude::*;

use event_records::re_exports::BlobDigest;
use id_base::{IdempotencyKey, SessionId, UploadId};
use protocol::{
    BlobRefW, ClientBody, LimitsW, PutBlobBegin, PutBlobChunk, PutBlobFinish, WireBytes, WireCodec,
    WireDigest, json_string_len,
};

use crate::view::UploadProgress;

/// Media type of uploaded message text.
pub(crate) const MESSAGE_MEDIA_TYPE: &str = "text/markdown";
/// Room for every other field of a message request besides its text.
const BODY_HEADROOM: usize = 4_096;
/// Fresh uploads after the master forgot one, before the change fails.
const MAX_RESTARTS: u32 = 3;

/// Whether `text` must go as a blob: too long inline, or too long once encoded.
pub(crate) fn needs_upload(text: &str, limits: &LimitsW, codec: WireCodec) -> bool {
    let encoded = match codec {
        WireCodec::Json => json_string_len(text),
        // Postcard: a varint length of at most 10 bytes, then the bytes.
        WireCodec::Postcard => text.len().saturating_add(10),
    };
    let max_body = usize::try_from(limits.max_body).unwrap_or(usize::MAX);
    let max_inline = usize::try_from(limits.max_inline_text).unwrap_or(usize::MAX);
    text.len() > max_inline || encoded.saturating_add(BODY_HEADROOM) > max_body
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Step {
    Begin,
    Chunk { upload: UploadId, received: u64 },
    Finish { upload: UploadId },
    Stored(BlobRefW),
}

/// Why an upload answer could not be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UploadFault {
    /// The master stored other bytes than the ones sent.
    DigestMismatch,
    /// The master forgot the upload too many times.
    TooManyRestarts,
}

/// One message's upload. Its text stays in the outbox entry's mutation.
#[derive(Clone, Debug)]
pub(crate) struct Upload {
    digest: BlobDigest,
    size: u64,
    key: IdempotencyKey,
    step: Step,
    restarts: u32,
}

impl Upload {
    pub(crate) fn new(text: &str, key: IdempotencyKey) -> Self {
        Self {
            digest: BlobDigest::of(text.as_bytes()),
            size: u64::try_from(text.len()).unwrap_or(u64::MAX),
            key,
            step: Step::Begin,
            restarts: 0,
        }
    }

    /// The stored blob, once the master confirmed it.
    pub(crate) const fn stored(&self) -> Option<&BlobRefW> {
        match &self.step {
            Step::Stored(blob) => Some(blob),
            _ => None,
        }
    }

    pub(crate) fn progress(&self) -> UploadProgress {
        let received = match &self.step {
            Step::Begin => 0,
            Step::Chunk { received, .. } => *received,
            Step::Finish { .. } | Step::Stored(_) => self.size,
        };
        UploadProgress {
            received,
            total: self.size,
        }
    }

    /// The next upload request, or `None` once stored.
    pub(crate) fn request(
        &self,
        session: SessionId,
        text: &str,
        max_chunk: usize,
    ) -> Option<ClientBody> {
        Some(match &self.step {
            Step::Begin => ClientBody::PutBlobBegin(PutBlobBegin {
                session_id: session,
                size: self.size,
                digest: WireDigest::from_bytes(self.digest.into_bytes()),
                media_type: String::from(MESSAGE_MEDIA_TYPE),
                name: None,
                idempotency_key: self.key,
            }),
            Step::Chunk { upload, received } => {
                let start = usize::try_from(*received).unwrap_or(usize::MAX);
                let end = start.saturating_add(max_chunk.max(1)).min(text.len());
                let data = text.as_bytes().get(start..end).unwrap_or_default();
                ClientBody::PutBlobChunk(PutBlobChunk {
                    upload_id: *upload,
                    offset: *received,
                    data: WireBytes::new(data.to_vec()),
                })
            }
            Step::Finish { upload } => {
                ClientBody::PutBlobFinish(PutBlobFinish { upload_id: *upload })
            }
            Step::Stored(_) => return None,
        })
    }

    fn own_blob(&self) -> BlobRefW {
        BlobRefW {
            digest: WireDigest::from_bytes(self.digest.into_bytes()),
            size: self.size,
            media_type: String::from(MESSAGE_MEDIA_TYPE),
        }
    }

    /// Continues from the master's `received`, or skips ahead when it already has the blob.
    pub(crate) fn ready(&mut self, upload: UploadId, received: u64, present: bool) {
        self.step = if present {
            Step::Stored(self.own_blob())
        } else {
            self.after(upload, received)
        };
    }

    fn after(&self, upload: UploadId, received: u64) -> Step {
        if received >= self.size {
            Step::Finish { upload }
        } else {
            Step::Chunk { upload, received }
        }
    }

    /// The master acknowledged bytes up to `received`.
    pub(crate) fn acked(&mut self, upload: UploadId, received: u64) {
        if matches!(self.step, Step::Chunk { upload: current, .. } if current == upload) {
            self.step = self.after(upload, received);
        }
    }

    /// The master holds a different offset than we sent: continue from it.
    pub(crate) fn resync(&mut self, received: u64) {
        if let Step::Chunk { upload, .. } | Step::Finish { upload } = self.step {
            self.step = self.after(upload, received);
        }
    }

    /// The master stored the blob; it must be exactly the bytes we sent.
    pub(crate) fn finished(&mut self, blob: BlobRefW) -> Result<(), UploadFault> {
        if blob.digest.into_bytes() != self.digest.into_bytes() || blob.size != self.size {
            return Err(UploadFault::DigestMismatch);
        }
        self.step = Step::Stored(blob);
        Ok(())
    }

    /// The staged upload expired or vanished: start over with a fresh key.
    pub(crate) fn restart(&mut self, key: IdempotencyKey) -> Result<(), UploadFault> {
        self.restarts = self.restarts.saturating_add(1);
        if self.restarts > MAX_RESTARTS {
            return Err(UploadFault::TooManyRestarts);
        }
        self.key = key;
        self.step = Step::Begin;
        Ok(())
    }

    /// A new connection: ask where the master stands by repeating Begin with
    /// the same key (S4 R-19).
    pub(crate) fn resume(&mut self) {
        if !matches!(self.step, Step::Stored(_)) {
            self.step = Step::Begin;
        }
    }

    /// Whether the last request sent was an upload step rather than the message.
    pub(crate) const fn in_progress(&self) -> bool {
        !matches!(self.step, Step::Stored(_))
    }
}
