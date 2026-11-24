//! Whole-text reads: a work item in detail, and a text blob read chunk by chunk.
use crate::prelude::*;

use event_records::re_exports::BlobDigest;
use id_base::{ItemId, SessionId};
use time_base::Timestamp;

use super::catalog::{BlobChunkView, WorkItemView};
use super::codes::AttemptState;
use super::intent::ReadRequest;
use super::session::{BlobRefView, ContentView};

/// Largest text blob [`BlobText`] reads: the upload bound of a message.
pub const MAX_BLOB_TEXT_BYTES: u64 = protocol::MAX_UPLOAD;

/// A work item read in full, as [`ReadRequest::GetWorkItem`] answers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkItemDetailView {
    /// The item as queues show it; its `preview` is cut at 512 bytes.
    pub item: WorkItemView,
    /// The whole message of a turn or edit-and-resend item; `None` for kinds
    /// without one. A [`ContentView::Blob`] is read with [`BlobText`].
    pub message: Option<ContentView>,
    /// Execution attempts, oldest first; at most `protocol::MAX_ATTEMPTS`.
    pub attempts: Vec<AttemptView>,
    /// Retries of this item, oldest first; at most `protocol::MAX_LINKED`.
    pub linked: Vec<ItemId>,
}

/// One execution attempt of a work item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AttemptView {
    /// Attempt number.
    pub attempt: u16,
    /// When it started.
    pub started_at: Timestamp,
    /// When it finished; `None` while it runs.
    pub finished_at: Option<Timestamp>,
    /// Its state.
    pub state: AttemptState,
}

/// What a [`BlobText`] read needs next.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum BlobTextStep {
    /// Send this read and push the chunk it returns.
    Read(ReadRequest),
    /// Every byte arrived and matched the digest.
    Done(String),
}

/// Reads a UTF-8 text blob chunk by chunk and checks it against its reference.
///
/// Sans-I/O: the caller sends each [`ReadRequest`] and pushes the reply's
/// chunk. A chunk out of order, past the size, or of another blob fails the
/// read, as does a whole blob whose digest or UTF-8 does not check out.
#[derive(Clone, Debug)]
pub struct BlobText {
    session: Q<SessionId>,
    blob: BlobRefView,
    chunk_len: u32,
    data: Vec<u8>,
}

impl BlobText {
    /// Starts a read of `blob` in `session`, at most `chunk_len` bytes per read;
    /// pass the master's chunk limit.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] naming `size` for a blob over
    /// [`MAX_BLOB_TEXT_BYTES`], or `chunk_len` for a zero chunk length.
    pub fn new(session: Q<SessionId>, blob: BlobRefView, chunk_len: u32) -> Result<Self, Error> {
        if blob.size > MAX_BLOB_TEXT_BYTES {
            return Err(client_state_err!(
                Invalid { field: "size" },
                "blob is too large to read as text"
            ));
        }
        if chunk_len == 0 {
            return Err(client_state_err!(
                Invalid { field: "chunk_len" },
                "chunk length must be positive"
            ));
        }
        Ok(Self {
            session,
            blob,
            chunk_len,
            data: Vec::new(),
        })
    }

    /// The first step: a read, or the text of an empty blob.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] naming `digest` for an empty blob whose digest is
    /// not that of no bytes.
    pub fn start(&mut self) -> Result<BlobTextStep, Error> {
        if self.blob.size == 0 {
            return self.finish();
        }
        Ok(BlobTextStep::Read(self.next_read()))
    }

    /// Takes the chunk the last read returned.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] naming `chunk` for a chunk of another blob or size,
    /// at another offset, past the size, or ending the blob too early or too
    /// late; naming `digest` or `utf8` when the whole blob does not check out.
    /// The read is then over: start a new one to retry.
    pub fn push(&mut self, chunk: BlobChunkView) -> Result<BlobTextStep, Error> {
        let bad = |why: &'static str| client_state_err!(Invalid { field: "chunk" }, why);
        if chunk.digest != self.blob.digest || chunk.total_size != self.blob.size {
            return Err(bad("chunk belongs to another blob"));
        }
        if chunk.offset != self.received() {
            return Err(bad("chunk is out of order"));
        }
        let end = u64::try_from(chunk.data.len())
            .ok()
            .and_then(|len| self.received().checked_add(len))
            .filter(|end| *end <= self.blob.size)
            .ok_or_else(|| bad("chunk runs past the blob"))?;
        let complete = end == self.blob.size;
        // An empty chunk short of the end would ask for the same bytes forever.
        if chunk.last != complete || (chunk.data.is_empty() && !complete) {
            return Err(bad("chunk ends the blob at the wrong place"));
        }
        self.data.extend_from_slice(&chunk.data);
        if complete {
            self.finish()
        } else {
            Ok(BlobTextStep::Read(self.next_read()))
        }
    }

    fn received(&self) -> u64 {
        u64::try_from(self.data.len()).unwrap_or(u64::MAX)
    }

    fn next_read(&self) -> ReadRequest {
        let left = self.blob.size.saturating_sub(self.received());
        ReadRequest::ReadBlob {
            session: self.session,
            digest: self.blob.digest,
            offset: self.received(),
            len: u32::try_from(left).unwrap_or(u32::MAX).min(self.chunk_len),
        }
    }

    fn finish(&mut self) -> Result<BlobTextStep, Error> {
        let data = std::mem::take(&mut self.data);
        if BlobDigest::of(&data) != self.blob.digest {
            return Err(client_state_err!(
                Invalid { field: "digest" },
                "blob does not match its digest"
            ));
        }
        String::from_utf8(data)
            .map(BlobTextStep::Done)
            .map_err(|error| {
                client_state_err!(Invalid { field: "utf8" }, "blob is not utf-8 text", error)
            })
    }
}
