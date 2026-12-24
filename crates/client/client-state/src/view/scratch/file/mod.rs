//! Reads one version of a scratch file, starting over when it changes.
use crate::prelude::*;

use id_base::SessionId;

use super::{ScratchChunkView, ScratchProblem, ScratchStamp};
use crate::view::intent::{IntentFailure, ReadRequest, RpcFailureDetail};

/// How often a [`ScratchFile`] starts over before it reports the change.
pub const MAX_SCRATCH_RESTARTS: u32 = 3;

/// What a [`ScratchFile`] needs next.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScratchFileStep {
    /// Send this read; pass its reply to [`ScratchFile::push`] and its failure to
    /// [`ScratchFile::failed`].
    Read(ReadRequest),
    /// The wanted part of one version of the file arrived.
    Done(ScratchContents),
}

/// The start of a file, or all of it, from a single version.
#[derive(Clone, Eq, PartialEq)]
pub struct ScratchContents {
    data: Vec<u8>,
    total_size: u64,
}

impl std::fmt::Debug for ScratchContents {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScratchContents")
            .field("len", &self.data.len())
            .field("total_size", &self.total_size)
            .finish()
    }
}

impl ScratchContents {
    /// The bytes.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The size of the whole file.
    pub const fn total_size(&self) -> u64 {
        self.total_size
    }

    /// Whether the file goes on after the bytes read.
    pub fn is_cut(&self) -> bool {
        len(&self.data) < self.total_size
    }

    /// The bytes as text, or `None` when they are not UTF-8. A character that the end of a
    /// cut read split is left out.
    pub fn text(&self) -> Option<&str> {
        match std::str::from_utf8(&self.data) {
            Ok(text) => Some(text),
            Err(error) if self.is_cut() && error.error_len().is_none() => self
                .data
                .get(..error.valid_up_to())
                .and_then(|whole| std::str::from_utf8(whole).ok()),
            Err(_not_text) => None,
        }
    }
}

/// Reads a scratch file part by part, all parts from the same version of it.
///
/// Sans-I/O: the caller sends each [`ReadRequest`] and passes on how it ended. When the
/// master refuses a part because the file changed, the read starts over, at most
/// [`MAX_SCRATCH_RESTARTS`] times.
#[derive(Clone, Debug)]
pub struct ScratchFile {
    session: Q<SessionId>,
    path: String,
    chunk_len: u32,
    max_bytes: u64,
    restarts: u32,
    version: Option<Version>,
    data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Version {
    stamp: ScratchStamp,
    total_size: u64,
}

impl ScratchFile {
    /// Prepares to read at most `max_bytes` from the start of `path`, at most `chunk_len`
    /// bytes at a time; pass the master's chunk limit.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] naming `chunk_len` or `max_bytes` when it is zero.
    pub fn new(
        session: Q<SessionId>,
        path: String,
        chunk_len: u32,
        max_bytes: u64,
    ) -> Result<Self, Error> {
        for (field, zero) in [("chunk_len", chunk_len == 0), ("max_bytes", max_bytes == 0)] {
            if zero {
                return Err(client_state_err!(
                    Invalid { field },
                    "scratch read bounds must be positive"
                ));
            }
        }
        Ok(Self {
            session,
            path,
            chunk_len,
            max_bytes,
            restarts: 0,
            version: None,
            data: Vec::new(),
        })
    }

    /// The first step.
    pub fn start(&mut self) -> ScratchFileStep {
        self.version = None;
        self.data.clear();
        ScratchFileStep::Read(self.next_read())
    }

    /// Reads on after `contents`, the last [`ScratchFileStep::Done`] of this reader, until
    /// `max_bytes` of the file are read. A file that changed since is read again from its start.
    pub fn resume(&mut self, contents: &ScratchContents, max_bytes: u64) -> ScratchFileStep {
        self.data.clear();
        self.data.extend_from_slice(contents.data());
        self.max_bytes = max_bytes.max(1);
        self.restarts = 0;
        if !contents.is_cut() || len(&self.data) >= self.max_bytes {
            self.data.clear();
            return ScratchFileStep::Done(contents.clone());
        }
        ScratchFileStep::Read(self.next_read())
    }

    /// Takes the part that the last read returned.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] naming `chunk` for a part of another version, at another
    /// offset, longer than asked for, or ending the file at the wrong place. The read is then
    /// over.
    pub fn push(&mut self, chunk: ScratchChunkView) -> Result<ScratchFileStep, Error> {
        let bad = |why: &'static str| client_state_err!(Invalid { field: "chunk" }, why);
        let version = Version {
            stamp: chunk.stamp,
            total_size: chunk.total_size,
        };
        if self.version.is_some_and(|known| known != version) {
            return Err(bad("part belongs to another version"));
        }
        if chunk.offset != len(&self.data) {
            return Err(bad("part is out of order"));
        }
        if len(&chunk.data) > u64::from(self.next_len()) {
            return Err(bad("part is longer than asked for"));
        }
        let end = chunk.offset.saturating_add(len(&chunk.data));
        // An empty part short of the end would ask for the same bytes forever.
        if end > chunk.total_size
            || chunk.last != (end == chunk.total_size)
            || (chunk.data.is_empty() && !chunk.last)
        {
            return Err(bad("part ends the file at the wrong place"));
        }
        self.version = Some(version);
        self.data.extend_from_slice(&chunk.data);
        if chunk.last || end >= self.max_bytes {
            return Ok(ScratchFileStep::Done(ScratchContents {
                data: std::mem::take(&mut self.data),
                total_size: chunk.total_size,
            }));
        }
        Ok(ScratchFileStep::Read(self.next_read()))
    }

    /// Takes the failure of the last read: starts over when the file changed.
    ///
    /// # Errors
    ///
    /// Returns `failure` itself when it ends the read: any other failure, or one change too
    /// many.
    pub fn failed(&mut self, failure: IntentFailure) -> Result<ScratchFileStep, IntentFailure> {
        let changed = match &failure {
            IntentFailure::Rejected(rpc) => {
                rpc.detail == RpcFailureDetail::Scratch(ScratchProblem::Changed)
            }
            _ => false,
        };
        if !changed || self.restarts >= MAX_SCRATCH_RESTARTS {
            return Err(failure);
        }
        self.restarts += 1;
        Ok(self.start())
    }

    fn next_len(&self) -> u32 {
        let left = self.max_bytes.saturating_sub(len(&self.data));
        u32::try_from(left).unwrap_or(u32::MAX).min(self.chunk_len)
    }

    fn next_read(&self) -> ReadRequest {
        ReadRequest::ReadScratch {
            session: self.session,
            path: self.path.clone(),
            offset: len(&self.data),
            len: self.next_len(),
            stamp: self.version.map(|version| version.stamp),
        }
    }
}

fn len(data: &[u8]) -> u64 {
    u64::try_from(data.len()).unwrap_or(u64::MAX)
}
