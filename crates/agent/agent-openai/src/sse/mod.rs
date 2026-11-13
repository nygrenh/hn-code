//! Incremental server-sent-events framing over arbitrary byte chunks.
use crate::prelude::*;

/// Largest buffered SSE event, in bytes.
const MAX_EVENT_BYTES: usize = 8 * 1024 * 1024;

/// Splits a byte stream into the `data` payloads of its events.
///
/// Lines end in LF or CRLF. Comments and other fields are ignored, and an
/// unterminated event at the end of the stream is discarded, per the SSE spec.
#[derive(Debug, Default)]
pub(crate) struct SseDecoder {
    buffer: Vec<u8>,
    // Bytes before `line_start` are consumed; `scanned` holds no line end.
    line_start: usize,
    scanned: usize,
    data: Vec<u8>,
    has_data: bool,
}

impl SseDecoder {
    /// Adds received bytes.
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<(), Error> {
        self.buffer.drain(..self.line_start);
        self.scanned -= self.line_start;
        self.line_start = 0;
        let buffered = self.buffer.len().saturating_add(self.data.len());
        if chunk.len() > MAX_EVENT_BYTES.saturating_sub(buffered) {
            return Err(agent_openai_err!(
                InvalidResponse,
                "provider stream event is too large"
            ));
        }
        self.buffer.extend_from_slice(chunk);
        Ok(())
    }

    /// Returns the next complete event's data, if one is buffered.
    pub(crate) fn next_event(&mut self) -> Result<Option<String>, Error> {
        while let Some(line_end) = self.next_line_end() {
            let line = self
                .buffer
                .get(self.line_start..line_end)
                .unwrap_or_default();
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let is_blank = line.is_empty();
            if let Some(value) = data_value(line) {
                if self.has_data {
                    self.data.push(b'\n');
                }
                self.data.extend_from_slice(value);
                self.has_data = true;
            }
            self.line_start = line_end.saturating_add(1);
            self.scanned = self.line_start;
            if is_blank && self.has_data {
                self.has_data = false;
                return decode_utf8(std::mem::take(&mut self.data)).map(Some);
            }
        }
        Ok(None)
    }

    fn next_line_end(&mut self) -> Option<usize> {
        let unscanned = self.buffer.get(self.scanned..)?;
        match unscanned.iter().position(|byte| *byte == b'\n') {
            Some(offset) => Some(self.scanned.saturating_add(offset)),
            None => {
                self.scanned = self.buffer.len();
                None
            }
        }
    }
}

fn data_value(line: &[u8]) -> Option<&[u8]> {
    let value = line.strip_prefix(b"data")?;
    if value.is_empty() {
        return Some(value);
    }
    let value = value.strip_prefix(b":")?;
    Some(value.strip_prefix(b" ").unwrap_or(value))
}

fn decode_utf8(bytes: Vec<u8>) -> Result<String, Error> {
    String::from_utf8(bytes).map_err(|error| {
        agent_openai_err!(InvalidResponse, "provider stream event is not utf-8", error)
    })
}
