//! A tool's live output as `ToolOutput` deltas within the wire bound.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::{Mutex, PoisonError};

use agent::re_exports::{OutputProgress, OutputStream};
use session::re_exports::ToolCallId;

use crate::{
    MAX_DELTA_BYTES, TurnDelta, TurnPort,
    chunk::{byte_pieces, incomplete_tail},
};

/// Per-pipe position: bytes offered so far and an unfinished UTF-8 sequence.
#[derive(Default)]
struct Pipe {
    offset: u64,
    held: Vec<u8>,
}

/// Turns executor output into ordered deltas of at most [`MAX_DELTA_BYTES`].
///
/// A UTF-8 sequence split across reads is held until it completes, so no delta
/// ends inside a character; [`Self::flush`] offers what is still held.
pub(super) struct DeltaProgress<'a> {
    port: &'a dyn TurnPort,
    tool_call: ToolCallId,
    pipes: Mutex<Pipes>,
}

#[derive(Default)]
struct Pipes {
    stdout: Pipe,
    stderr: Pipe,
}

impl Pipes {
    const fn get(&mut self, stream: OutputStream) -> &mut Pipe {
        match stream {
            OutputStream::Stdout => &mut self.stdout,
            OutputStream::Stderr => &mut self.stderr,
        }
    }
}

impl<'a> DeltaProgress<'a> {
    pub(super) fn new(port: &'a dyn TurnPort, tool_call: ToolCallId) -> Self {
        Self {
            port,
            tool_call,
            pipes: Mutex::new(Pipes::default()),
        }
    }

    /// Offers held bytes of both pipes; called once the tool returned.
    pub(super) fn flush(&self) {
        let mut pipes = self.pipes.lock().unwrap_or_else(PoisonError::into_inner);
        for stream in [OutputStream::Stdout, OutputStream::Stderr] {
            let pipe = pipes.get(stream);
            let held = std::mem::take(&mut pipe.held);
            self.offer(stream, pipe, &held);
        }
    }

    fn offer(&self, stream: OutputStream, pipe: &mut Pipe, bytes: &[u8]) {
        for piece in byte_pieces(bytes, MAX_DELTA_BYTES) {
            self.port.delta(TurnDelta::ToolOutput {
                tool_call: self.tool_call,
                stream,
                offset: pipe.offset,
                data: piece.to_vec(),
            });
            let len = u64::try_from(piece.len()).unwrap_or(u64::MAX);
            pipe.offset = pipe.offset.saturating_add(len);
        }
    }
}

impl OutputProgress for DeltaProgress<'_> {
    fn output(&self, stream: OutputStream, chunk: &[u8]) {
        let mut pipes = self.pipes.lock().unwrap_or_else(PoisonError::into_inner);
        let pipe = pipes.get(stream);
        let mut bytes = std::mem::take(&mut pipe.held);
        bytes.extend_from_slice(chunk);
        let ready = incomplete_tail(&bytes).unwrap_or(bytes.len());
        pipe.held = bytes.split_off(ready);
        self.offer(stream, pipe, &bytes);
    }
}
