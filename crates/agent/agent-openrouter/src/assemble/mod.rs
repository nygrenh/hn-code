//! Turns stream chunks into the event order `ModelProvider::stream` promises.
use crate::prelude::*;

use crate::{
    details::DetailsMerger,
    status,
    wire::stream::{StreamChunk, StreamDelta, WireToolCallDelta},
};
use agent::{MAX_TOOL_ARGS_BYTES, ServedModel, ServedProvider};
use json_base::serde_json;
use observe_base::tracing::debug;
use std::collections::{HashMap, HashSet, VecDeque};

const DONE: &str = "[DONE]";
// Cap on retained pending-call bytes per round: names, ids, early args and entry overhead.
const MAX_PENDING_BYTES: usize = 2 * MAX_TOOL_ARGS_BYTES;
// Charged per call entry for its slot, index record and id set entry.
const ENTRY_OVERHEAD: usize = 128;
const ERROR_FINISH: &str = "error";

/// A tool call being assembled; deltas of one call share a wire `index`.
#[derive(Debug)]
struct OpenCall {
    id: Option<String>,
    name: Option<String>,
    started: Option<ProviderCallId>,
    // Arguments that arrived before the id and name did.
    early_args: String,
    args_bytes: usize,
}

/// Stateful parser for the `data` payloads of one model round.
#[derive(Debug, Default)]
pub(crate) struct EventAssembler {
    next_block: u32,
    open_block: Option<(BlockIndex, BlockKind)>,
    // Issuance order; an ended call leaves a `None` slot.
    calls: Vec<Option<OpenCall>>,
    by_index: HashMap<u32, usize>,
    pending_bytes: usize,
    seen_ids: HashSet<ProviderCallId>,
    details: DetailsMerger,
    served_model: Option<String>,
    served_provider: Option<String>,
    finish: Option<FinishReason>,
    usage: Option<TokenUsage>,
    ended: bool,
}

impl EventAssembler {
    /// Returns whether `Finish` has been emitted.
    pub(crate) const fn ended(&self) -> bool {
        self.ended
    }

    /// Handles one SSE payload, appending the events it produces.
    pub(crate) fn on_data(
        &mut self,
        data: &str,
        out: &mut VecDeque<ModelEvent>,
    ) -> Result<(), Error> {
        if self.ended {
            return Err(agent_openrouter_err!(
                InvalidResponse,
                "provider sent data after finishing"
            ));
        }
        if data.trim() == DONE {
            return self.finish_round(out);
        }
        let chunk: StreamChunk = serde_json::from_str(data).map_err(|error| {
            agent_openrouter_err!(InvalidResponse, "provider stream event is malformed", error)
        })?;
        if let Some(error) = chunk.error {
            return Err(status::in_stream_error(&error));
        }
        if self.served_model.is_none() {
            self.served_model = chunk.model.filter(|model| !model.is_empty());
        }
        if self.served_provider.is_none() {
            self.served_provider = chunk.provider.filter(|provider| !provider.is_empty());
        }
        if let Some(usage) = chunk.usage {
            if self.usage.is_some() {
                return Err(agent_openrouter_err!(
                    InvalidResponse,
                    "provider sent usage more than once"
                ));
            }
            self.usage = Some(usage.into());
        }
        let mut choices = chunk.choices.unwrap_or_default().into_iter();
        let Some(choice) = choices.next() else {
            return Ok(());
        };
        if choices.next().is_some() {
            return Err(agent_openrouter_err!(
                InvalidResponse,
                "provider stream event has several choices"
            ));
        }
        if let Some(delta) = choice.delta {
            self.on_delta(delta, out)?;
        }
        if let Some(reason) = choice.finish_reason {
            if reason == ERROR_FINISH {
                return Err(agent_openrouter_err!(
                    Unavailable,
                    "provider reported a stream failure"
                ));
            }
            // The usage chunk repeats the finish reason; the first one stands.
            if self.finish.is_none() {
                self.finish = Some(finish_reason(&reason));
                self.end_open_calls(out)?;
            }
        }
        Ok(())
    }

    /// Handles the end of the response body.
    pub(crate) fn on_eof(&mut self, out: &mut VecDeque<ModelEvent>) -> Result<(), Error> {
        if self.ended {
            return Ok(());
        }
        if self.finish.is_none() {
            return Err(agent_openrouter_err!(
                Transport,
                "provider stream ended before the round finished"
            ));
        }
        self.finish_round(out)
    }

    fn on_delta(
        &mut self,
        delta: StreamDelta,
        out: &mut VecDeque<ModelEvent>,
    ) -> Result<(), Error> {
        let mut details_text = String::new();
        for piece in delta.reasoning_details.unwrap_or_default() {
            self.ensure_not_finished()?;
            if let Some(text) = self.details.push(piece)? {
                details_text.push_str(&text);
            }
        }
        // OpenRouter mirrors detail text in `reasoning`; prefer the plain field.
        let thinking = delta
            .reasoning
            .filter(|text| !text.is_empty())
            .or(Some(details_text));
        self.on_block_text(BlockKind::Thinking, thinking, out)?;
        let text = delta.content.filter(|text| !text.is_empty());
        self.on_block_text(BlockKind::Text, text.or(delta.refusal), out)?;
        for call in delta.tool_calls.unwrap_or_default() {
            self.on_tool_delta(call, out)?;
        }
        Ok(())
    }

    fn on_block_text(
        &mut self,
        kind: BlockKind,
        text: Option<String>,
        out: &mut VecDeque<ModelEvent>,
    ) -> Result<(), Error> {
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            return Ok(());
        };
        self.ensure_not_finished()?;
        let index = match self.open_block {
            Some((index, open_kind)) if open_kind == kind => index,
            _ => {
                let index = BlockIndex::new(self.next_block);
                self.next_block = self.next_block.saturating_add(1);
                self.open_block = Some((index, kind));
                out.push_back(ModelEvent::BlockStart { index, kind });
                index
            }
        };
        out.push_back(match kind {
            BlockKind::Text => ModelEvent::TextDelta { index, text },
            BlockKind::Thinking => ModelEvent::ThinkingDelta { index, text },
        });
        Ok(())
    }

    fn on_tool_delta(
        &mut self,
        delta: WireToolCallDelta,
        out: &mut VecDeque<ModelEvent>,
    ) -> Result<(), Error> {
        self.ensure_not_finished()?;
        let id = delta.id.filter(|id| !id.is_empty());
        let (name, args) = delta
            .function
            .map_or((None, None), |function| (function.name, function.arguments));
        let name = name.filter(|name| !name.is_empty());
        let position = self.call_position(delta.index, id.as_deref(), out)?;
        let call = self
            .calls
            .get_mut(position)
            .and_then(Option::as_mut)
            .ok_or_else(call_lost)?;
        let mut charge = 0usize;
        if call.id.is_none()
            && let Some(id) = id
        {
            charge = charge.saturating_add(id.len());
            call.id = Some(id);
        }
        if call.name.is_none()
            && let Some(name) = name
        {
            charge = charge.saturating_add(name.len());
            call.name = Some(name);
        }
        if let Some(args) = args.filter(|args| !args.is_empty()) {
            call.args_bytes = call.args_bytes.saturating_add(args.len());
            if call.args_bytes > MAX_TOOL_ARGS_BYTES {
                return Err(agent_openrouter_err!(
                    InvalidResponse,
                    "provider tool arguments are too large"
                ));
            }
            match &call.started {
                Some(call_id) => out.push_back(ModelEvent::ToolArgsDelta {
                    call_id: call_id.clone(),
                    json: args,
                }),
                None => {
                    charge = charge.saturating_add(args.len());
                    call.early_args.push_str(&args);
                }
            }
        }
        self.charge(charge)?;
        self.start_if_ready(position, out)
    }

    // A new id at a known index is a new call: some upstreams send every call at index 0.
    fn call_position(
        &mut self,
        index: u32,
        id: Option<&str>,
        out: &mut VecDeque<ModelEvent>,
    ) -> Result<usize, Error> {
        if let Some(position) = self.by_index.get(&index).copied() {
            let call = self
                .calls
                .get(position)
                .and_then(Option::as_ref)
                .ok_or_else(call_lost)?;
            let is_new_call = id.is_some() && call.id.is_some() && call.id.as_deref() != id;
            if !is_new_call {
                return Ok(position);
            }
            let call = self
                .calls
                .get_mut(position)
                .and_then(Option::take)
                .ok_or_else(call_lost)?;
            self.by_index.remove(&index);
            end_call(call, out)?;
        }
        self.charge(ENTRY_OVERHEAD)?;
        let position = self.calls.len();
        self.calls.push(Some(OpenCall {
            id: None,
            name: None,
            started: None,
            early_args: String::new(),
            args_bytes: 0,
        }));
        self.by_index.insert(index, position);
        Ok(position)
    }

    // Cumulative, checked: refunds never happen, so sparse or tiny calls cannot dodge the cap.
    fn charge(&mut self, bytes: usize) -> Result<(), Error> {
        self.pending_bytes = self
            .pending_bytes
            .checked_add(bytes)
            .filter(|total| *total <= MAX_PENDING_BYTES)
            .ok_or_else(|| {
                agent_openrouter_err!(InvalidResponse, "provider tool calls are too large")
            })?;
        Ok(())
    }

    fn start_if_ready(
        &mut self,
        position: usize,
        out: &mut VecDeque<ModelEvent>,
    ) -> Result<(), Error> {
        let call = self
            .calls
            .get(position)
            .and_then(Option::as_ref)
            .ok_or_else(call_lost)?;
        let (false, Some(id), Some(name)) =
            (call.started.is_some(), call.id.as_ref(), call.name.as_ref())
        else {
            return Ok(());
        };
        let id_len = id.len();
        let call_id = ProviderCallId::try_new(id.as_str()).map_err(invalid_tool_call)?;
        let name = ToolName::try_new(name.as_str()).map_err(invalid_tool_call)?;
        // The id is held by the call and by `seen_ids`.
        self.charge(id_len.saturating_mul(2))?;
        if !self.seen_ids.insert(call_id.clone()) {
            return Err(agent_openrouter_err!(
                InvalidResponse,
                "provider repeated a tool call id"
            ));
        }
        let call = self
            .calls
            .get_mut(position)
            .and_then(Option::as_mut)
            .ok_or_else(call_lost)?;
        call.started = Some(call_id.clone());
        let early_args = std::mem::take(&mut call.early_args);
        self.open_block = None;
        out.push_back(ModelEvent::ToolCallStart {
            call_id: call_id.clone(),
            name,
        });
        if !early_args.is_empty() {
            out.push_back(ModelEvent::ToolArgsDelta {
                call_id,
                json: early_args,
            });
        }
        Ok(())
    }

    fn end_open_calls(&mut self, out: &mut VecDeque<ModelEvent>) -> Result<(), Error> {
        self.by_index.clear();
        for call in std::mem::take(&mut self.calls).into_iter().flatten() {
            // Length or a filter may cut a call before it can be named.
            if call.started.is_none()
                && matches!(
                    self.finish,
                    Some(FinishReason::MaxTokens | FinishReason::ContentFilter)
                )
            {
                out.push_back(ModelEvent::ToolCallCut);
                continue;
            }
            end_call(call, out)?;
        }
        Ok(())
    }

    fn finish_round(&mut self, out: &mut VecDeque<ModelEvent>) -> Result<(), Error> {
        self.end_open_calls(out)?;
        let called = !self.seen_ids.is_empty();
        let reason = match self.finish.unwrap_or(FinishReason::Other) {
            FinishReason::ToolUse if !called => {
                return Err(agent_openrouter_err!(
                    InvalidResponse,
                    "provider finished for tool use without a tool call"
                ));
            }
            // Some upstreams report a plain stop even after tool calls.
            FinishReason::EndTurn | FinishReason::Other if called => FinishReason::ToolUse,
            reason => reason,
        };
        if let Some(event) = self.served() {
            out.push_back(event);
        }
        if let Some(state) = self.details.finish() {
            out.push_back(ModelEvent::ReplayState(state));
        }
        if let Some(usage) = self.usage.take() {
            out.push_back(ModelEvent::Usage(usage));
        }
        out.push_back(ModelEvent::Finish { reason });
        self.ended = true;
        Ok(())
    }

    // Attribution is informational: an unrepresentable name is left out, not fatal.
    fn served(&mut self) -> Option<ModelEvent> {
        let model = ServedModel::try_new(self.served_model.take()?)
            .inspect_err(|_| debug!("provider served model name is not a label"))
            .ok()?;
        let provider = self.served_provider.take().and_then(|provider| {
            ServedProvider::try_new(provider)
                .inspect_err(|_| debug!("provider served provider name is not a label"))
                .ok()
        });
        Some(ModelEvent::Served { model, provider })
    }

    fn ensure_not_finished(&self) -> Result<(), Error> {
        if self.finish.is_some() {
            return Err(agent_openrouter_err!(
                InvalidResponse,
                "provider sent content after finishing"
            ));
        }
        Ok(())
    }
}

fn end_call(call: OpenCall, out: &mut VecDeque<ModelEvent>) -> Result<(), Error> {
    let call_id = call.started.ok_or_else(|| {
        agent_openrouter_err!(InvalidResponse, "provider tool call has no id or name")
    })?;
    out.push_back(ModelEvent::ToolCallEnd { call_id });
    Ok(())
}

fn finish_reason(wire: &str) -> FinishReason {
    match wire {
        "stop" => FinishReason::EndTurn,
        "tool_calls" | "function_call" => FinishReason::ToolUse,
        "length" => FinishReason::MaxTokens,
        "content_filter" => FinishReason::ContentFilter,
        _ => FinishReason::Other,
    }
}

fn invalid_tool_call(error: agent::Error) -> Error {
    agent_openrouter_err!(InvalidResponse, "provider tool call is invalid", error)
}

fn call_lost() -> Error {
    agent_openrouter_err!(Internal, "open tool call is missing")
}
