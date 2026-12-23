//! Cancel-safe reading of length-prefixed frames.
use crate::prelude::*;

use frame_protocol::{Envelope, MAX_FRAME_BYTES};
use tokio::io::{AsyncRead, AsyncReadExt};

const HEADER: usize = 4;

/// Collects one frame at a time; a dropped read loses nothing.
#[derive(Debug)]
pub(super) struct FrameReader<R> {
    reader: R,
    buffer: Vec<u8>,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub(super) const fn new(reader: R) -> Self {
        Self {
            reader,
            buffer: Vec::new(),
        }
    }

    /// Reads the next frame. The length is checked before its body is read.
    pub(super) async fn frame(&mut self) -> Result<Envelope, Error> {
        loop {
            let wanted = self.wanted()?;
            let missing = wanted.saturating_sub(self.buffer.len());
            if missing == 0 {
                let frame = frame_protocol::decode(&self.buffer).map_err(super::protocol);
                self.buffer.clear();
                return frame;
            }
            let read = (&mut self.reader)
                .take(missing as u64)
                .read_buf(&mut self.buffer)
                .await
                .map_err(|error| script_err!(HelperLost, "cannot read from the helper", error))?;
            if read == 0 {
                return Err(script_err!(
                    HelperLost,
                    "the helper closed its output before it finished"
                ));
            }
        }
    }

    /// Returns how many bytes the current frame needs, as far as is known.
    fn wanted(&self) -> Result<usize, Error> {
        let Some(header) = self.buffer.first_chunk::<HEADER>() else {
            return Ok(HEADER);
        };
        let length = u32::from_be_bytes(*header) as usize;
        if length == 0 || length > MAX_FRAME_BYTES {
            return Err(script_err!(
                Protocol,
                "the helper sent an invalid frame length"
            ));
        }
        Ok(HEADER + length)
    }
}
