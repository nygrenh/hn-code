//! Running process output: per-stream tails for late joiners and gap resync.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::fmt;

use exec::OutputStream;
use session::re_exports::ToolCallId;

/// Bytes kept per stream: the late joiner's snapshot (S3-3 §6.3).
const TAIL_BYTES: usize = 16 * 1024;

/// Live output bytes of a tool call or workspace item, at their stream offset.
///
/// A workspace item's output carries the item id's bytes as its tool call id.
#[derive(Clone, Eq, PartialEq)]
pub struct OutputChunk {
    /// The call, or the workspace item.
    pub tool_call_id: ToolCallId,
    /// The pipe.
    pub stream: OutputStream,
    /// The offset of `data` within the stream.
    pub offset: u64,
    /// At most 8 KiB.
    pub data: Vec<u8>,
}

impl fmt::Debug for OutputChunk {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OutputChunk")
            .field("tool_call_id", &self.tool_call_id)
            .field("stream", &self.stream)
            .field("offset", &self.offset)
            .field("data_bytes", &self.data.len())
            .finish()
    }
}

/// One stream's contiguous tail.
#[derive(Debug, Default)]
struct Tail {
    end: u64,
    data: Vec<u8>,
}

impl Tail {
    /// Places `data` at `offset`; a hole restarts the tail there.
    fn place(&mut self, offset: u64, data: &[u8]) {
        let end = offset.saturating_add(len64(data.len()));
        if end <= self.end {
            return;
        }
        if offset > self.end {
            self.data.clear();
            self.data.extend_from_slice(data);
        } else {
            let skip = usize::try_from(self.end - offset).unwrap_or(usize::MAX);
            self.data
                .extend_from_slice(data.get(skip..).unwrap_or_default());
        }
        self.end = end;
        if let Some(excess) = self.data.len().checked_sub(TAIL_BYTES) {
            self.data.drain(..excess);
        }
    }
}

/// Both streams of one running output.
#[derive(Debug, Default)]
pub(super) struct Output {
    stdout: Tail,
    stderr: Tail,
}

impl Output {
    fn tail(&mut self, stream: OutputStream) -> &mut Tail {
        match stream {
            OutputStream::Stdout => &mut self.stdout,
            OutputStream::Stderr => &mut self.stderr,
        }
    }

    /// The end offset of `stream`, where the next unplaced chunk starts.
    pub(super) fn end(&mut self, stream: OutputStream) -> u64 {
        self.tail(stream).end
    }

    pub(super) fn place(&mut self, stream: OutputStream, offset: u64, data: &[u8]) {
        self.tail(stream).place(offset, data);
    }

    /// The kept tails as chunks of at most `max` bytes, at their offsets.
    pub(super) fn snapshot(&self, tool_call_id: ToolCallId, max: usize) -> Vec<OutputChunk> {
        let mut chunks = Vec::new();
        for (stream, tail) in [
            (OutputStream::Stdout, &self.stdout),
            (OutputStream::Stderr, &self.stderr),
        ] {
            let mut offset = tail.end.saturating_sub(len64(tail.data.len()));
            for piece in tail.data.chunks(max.max(1)) {
                chunks.push(OutputChunk {
                    tool_call_id,
                    stream,
                    offset,
                    data: piece.to_vec(),
                });
                offset = offset.saturating_add(len64(piece.len()));
            }
        }
        chunks
    }
}

pub(super) fn len64(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}
