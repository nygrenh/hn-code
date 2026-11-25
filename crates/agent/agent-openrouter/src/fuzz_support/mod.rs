//! Parser entry points for cargo-fuzz. Never panics on any input.
use crate::prelude::*;

use crate::{assemble::EventAssembler, catalog::parse_catalog, status::status_error};
use agent_http_base::{SseDecoder, reqwest::StatusCode};
use std::collections::VecDeque;

/// Runs SSE framing and event assembly over `bytes`, then the end of stream.
pub fn parse_stream_bytes(bytes: &[u8]) {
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
    let _result = assembler.on_eof(&mut events);
}

/// Runs the catalogue parser over `bytes`.
pub fn parse_catalog_bytes(bytes: &[u8]) {
    let _result = parse_catalog(bytes);
}

/// Runs the error body classification over `bytes`.
pub fn parse_error_bytes(bytes: &[u8]) {
    let _error = status_error(StatusCode::BAD_REQUEST, None, bytes);
}
