//! Decoder entry points for cargo-fuzz. Never panics on any input.
use crate::prelude::*;

/// Runs the SSE framing over `bytes`, split at `split` to exercise buffering.
pub fn decode_sse_bytes(bytes: &[u8], split: usize) {
    let mut decoder = SseDecoder::new();
    let (head, tail) = bytes.split_at(split.min(bytes.len()));
    for chunk in [head, tail] {
        if decoder.push(chunk).is_err() {
            return;
        }
        while let Ok(Some(_data)) = decoder.next_event() {}
    }
}
