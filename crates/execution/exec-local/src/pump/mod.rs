//! Copies both pipes to progress, the spool and a bounded tail.
use crate::prelude::*;

use std::collections::VecDeque;

use exec::{OutputProgress, OutputSpool, OutputStream};
use tokio::{
    io::AsyncReadExt,
    process::{ChildStderr, ChildStdout},
};

const CHUNK_BYTES: usize = 8 * 1024;

/// The last `limit` bytes of the combined output and the total length.
pub(crate) struct Tail {
    limit: usize,
    bytes: VecDeque<u8>,
    total: u64,
}

impl Tail {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            bytes: VecDeque::with_capacity(limit),
            total: 0,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        self.total = self
            .total
            .saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
        self.bytes.extend(chunk);
        let excess = self.bytes.len().saturating_sub(self.limit);
        self.bytes.drain(..excess);
    }

    /// Returns the preview bytes and the total.
    pub(crate) fn into_parts(self) -> (Vec<u8>, u64) {
        (self.bytes.into(), self.total)
    }

    /// Reports whether the preview leaves out a prefix.
    pub(crate) fn truncated(&self) -> bool {
        self.total > u64::try_from(self.bytes.len()).unwrap_or(u64::MAX)
    }
}

/// Reads both pipes to EOF in arrival order.
///
/// Every chunk goes to `progress`, the tail and `spool`; a spool error ends the pump.
/// Reads are cancel-safe, so dropping the future loses no byte already handed on.
pub(crate) async fn pump(
    mut stdout: ChildStdout,
    mut stderr: ChildStderr,
    spool: &dyn OutputSpool,
    progress: &dyn OutputProgress,
    limit: usize,
) -> Result<Tail, exec::Error> {
    let mut tail = Tail::new(limit);
    let mut out = vec![0_u8; CHUNK_BYTES];
    let mut err = vec![0_u8; CHUNK_BYTES];
    let (mut out_open, mut err_open) = (true, true);
    while out_open || err_open {
        let (stream, read) = tokio::select! {
            read = stdout.read(&mut out), if out_open => (OutputStream::Stdout, read),
            read = stderr.read(&mut err), if err_open => (OutputStream::Stderr, read),
        };
        let length = read.map_err(|error| {
            crate::executor::into_port(exec_local_err!(Io, "failed to read command output", error))
        })?;
        let buffer = match stream {
            OutputStream::Stdout => &out,
            OutputStream::Stderr => &err,
        };
        let Some(chunk) = buffer.get(..length).filter(|chunk| !chunk.is_empty()) else {
            match stream {
                OutputStream::Stdout => out_open = false,
                OutputStream::Stderr => err_open = false,
            }
            continue;
        };
        progress.output(stream, chunk);
        tail.push(chunk);
        spool.append(chunk.to_vec()).await.map_err(|error| {
            error_base::translate(
                error,
                exec::ErrorKind::Spool,
                "failed to spool command output",
            )
        })?;
    }
    Ok(tail)
}
