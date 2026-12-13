//! Parser entry points for cargo-fuzz. Never panics on any input.
use crate::prelude::*;

use crate::{assemble::EventAssembler, status::status_error};
use agent_http_base::{SseDecoder, reqwest::StatusCode};
use std::collections::VecDeque;

/// Runs the SSE framing and event assembly over `bytes`.
pub fn parse_sse_bytes(bytes: &[u8]) {
    let mut decoder = SseDecoder::new();
    let mut assembler = EventAssembler::default();
    let mut events: VecDeque<ModelEvent> = VecDeque::new();
    if decoder.push(bytes).is_err() {
        return;
    }
    while let Ok(Some(data)) = decoder.next_event() {
        if assembler.on_data(&data, &mut events).is_err() {
            return;
        }
        events.clear();
    }
}

/// Runs the error body classification over `bytes`.
pub fn parse_response_bytes(bytes: &[u8]) {
    let _error = status_error(StatusCode::BAD_REQUEST, None, bytes);
}

/// Runs the bounded local model-list JSON parser over `bytes`.
pub fn parse_local_models_bytes(bytes: &[u8]) {
    crate::provider::fuzz_parse_local_models(bytes);
}
