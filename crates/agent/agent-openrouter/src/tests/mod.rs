//! Private parser, merger, request-body and classification tests.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::assertions_on_result_states,
    reason = "test assertions and fixtures"
)]
use crate::prelude::*;

use crate::{
    assemble::EventAssembler,
    catalog::parse_catalog,
    details::DetailsMerger,
    status::{in_stream_error, status_error},
    wire::{request::RequestBody, stream::WireError},
};
use agent::{
    ChatBlock, ChatRequestParts, MAX_CATALOG_MODELS, MAX_PROVIDER_DETAIL_BYTES,
    MAX_REPLAY_STATE_BYTES, ModelCallRef, ModelParam, ProviderDetail, ReplayFormat, ReplayState,
    ToolArgs, ToolCallRequest,
};
use agent_http_base::{SseDecoder, reqwest::StatusCode};
use id_base::TurnId;
use money_base::{PicoUsd, Price};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::{collections::VecDeque, num::NonZeroU32, time::Duration};

mod catalog;
mod request;
mod status;
mod stream;

const MODEL: &str = "anthropic/claude-sonnet-4.5";

fn data(value: &Value) -> String {
    format!("data: {value}\n\n")
}

/// Runs a whole SSE transcript through the decoder and assembler.
fn assemble_chunks(chunks: &[&[u8]]) -> Result<Vec<ModelEvent>, ErrorKind> {
    let mut decoder = SseDecoder::new();
    let mut assembler = EventAssembler::default();
    let mut events = VecDeque::new();
    for chunk in chunks {
        decoder
            .push(chunk)
            .map_err(|error| Error::from(error).kind())?;
        while let Some(data) = decoder
            .next_event()
            .map_err(|error| Error::from(error).kind())?
        {
            assembler
                .on_data(&data, &mut events)
                .map_err(|error| error.kind())?;
        }
    }
    assembler
        .on_eof(&mut events)
        .map_err(|error| error.kind())?;
    Ok(events.into_iter().collect())
}

fn assemble(transcript: &str) -> Result<Vec<ModelEvent>, ErrorKind> {
    assemble_chunks(&[transcript.as_bytes()])
}

fn config() -> OpenRouterConfig {
    OpenRouterConfig::try_new("sk-or-test", MODEL).unwrap()
}

fn chat(messages: Vec<ChatMessage>) -> ChatRequest {
    ChatRequest::try_new(ChatRequestParts {
        call: ModelCallRef::new(TurnId::random().unwrap(), 1),
        system: None,
        messages,
        tools: Vec::new(),
    })
    .unwrap()
}

fn user(text: &str) -> ChatMessage {
    ChatMessage::User {
        text: text.to_owned(),
    }
}

fn body_json(config: &OpenRouterConfig, request: &ChatRequest) -> String {
    serde_json::to_string(&RequestBody::try_new(config, request).unwrap()).unwrap()
}
