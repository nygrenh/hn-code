//! Turns stream chunks into the event order `ModelProvider::stream` promises.
use crate::prelude::*;

use crate::{
    status,
    wire::{StreamChunk, WireToolCallDelta},
};
use agent::{MAX_TOOL_ARGS_BYTES, ServedModel};
use json_base::serde_json;
use std::collections::{HashSet, VecDeque};

const DONE: &str = "[DONE]";
const MAX_TOOL_CALLS_PER_ROUND: usize = 128;

/// A tool call being assembled; deltas of one call share a wire `index`.
#[derive(Debug)]
struct OpenCall {
    index: u32,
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
    open_calls: Vec<OpenCall>,
    seen_ids: HashSet<ProviderCallId>,
    finish: Option<FinishReason>,
    usage: Option<TokenUsage>,
    served: bool,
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
        if data.trim() == DONE {
            if self.ended {
                return Err(agent_openai_err!(
                    InvalidResponse,
                    "provider sent data after finishing"
                ));
            }
            return self.finish_round(out);
        }
        if self.ended {
            return Err(agent_openai_err!(
                InvalidResponse,
                "provider sent data after finishing"
            ));
        }
        let chunk: StreamChunk = serde_json::from_str(data).map_err(|error| {
            agent_openai_err!(InvalidResponse, "provider stream event is malformed", error)
        })?;
        if let Some(error) = chunk.error {
            return Err(status::in_stream_error(&error));
        }
        self.on_model(chunk.model, out)?;
        if let Some(usage) = chunk.usage {
            if self.usage.is_some() {
                return Err(agent_openai_err!(
                    InvalidResponse,
                    "provider sent usage metadata more than once"
                ));
            }
            self.usage = Some(usage.into());
        }
        let mut choices = chunk.choices.unwrap_or_default().into_iter();
        let Some(choice) = choices.next() else {
            return Ok(());
        };
        if choices.next().is_some() {
            return Err(agent_openai_err!(
                InvalidResponse,
                "provider stream event has several choices"
            ));
        }
        if let Some(delta) = choice.delta {
            let thinking = delta.reasoning_content.or(delta.reasoning);
            self.on_block_text(BlockKind::Thinking, thinking, out)?;
            let text = delta.content.filter(|text| !text.is_empty());
            self.on_block_text(BlockKind::Text, text.or(delta.refusal), out)?;
            for call in delta.tool_calls.unwrap_or_default() {
                self.on_tool_delta(call, out)?;
            }
        }
        if let Some(reason) = choice.finish_reason {
            if self.finish.is_some() {
                return Err(agent_openai_err!(
                    InvalidResponse,
                    "provider sent finish metadata more than once"
                ));
            }
            self.finish = Some(finish_reason(&reason));
            self.end_open_calls(out)?;
        }
        Ok(())
    }

    /// Handles the end of the response body.
    pub(crate) fn on_eof(&mut self, out: &mut VecDeque<ModelEvent>) -> Result<(), Error> {
        if self.ended {
            return Ok(());
        }
        if self.finish.is_none() {
            return Err(agent_openai_err!(
                Transport,
                "provider stream ended before the round finished"
            ));
        }
        self.finish_round(out)
    }

    // Every chunk names the model; the first non-empty name is reported once.
    fn on_model(
        &mut self,
        model: Option<String>,
        out: &mut VecDeque<ModelEvent>,
    ) -> Result<(), Error> {
        let Some(model) = model.filter(|model| !model.is_empty()) else {
            return Ok(());
        };
        if self.served {
            return Ok(());
        }
        let model = ServedModel::try_new(model).map_err(|error| {
            agent_openai_err!(InvalidResponse, "provider served model is invalid", error)
        })?;
        self.served = true;
        out.push_back(ModelEvent::Served {
            model,
            provider: None,
        });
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
        let call = self.open_calls.get_mut(position).ok_or_else(call_lost)?;
        if call.id.is_none() {
            call.id = id;
        }
        if call.name.is_none() {
            call.name = name;
        }
        if let Some(args) = args.filter(|args| !args.is_empty()) {
            call.args_bytes = call.args_bytes.saturating_add(args.len());
            if call.args_bytes > MAX_TOOL_ARGS_BYTES {
                return Err(agent_openai_err!(
                    InvalidResponse,
                    "provider tool arguments are too large"
                ));
            }
            match &call.started {
                Some(call_id) => out.push_back(ModelEvent::ToolArgsDelta {
                    call_id: call_id.clone(),
                    json: args,
                }),
                None => call.early_args.push_str(&args),
            }
        }
        self.start_if_ready(position, out)
    }

    // A new id at a known index is a new call: some servers send every call at index 0.
    fn call_position(
        &mut self,
        index: u32,
        id: Option<&str>,
        out: &mut VecDeque<ModelEvent>,
    ) -> Result<usize, Error> {
        let existing = self.open_calls.iter().position(|call| call.index == index);
        if let Some(position) = existing {
            let call = self.open_calls.get(position).ok_or_else(call_lost)?;
            let is_new_call = id.is_some() && call.id.is_some() && call.id.as_deref() != id;
            if !is_new_call {
                return Ok(position);
            }
            let call = self.open_calls.remove(position);
            end_call(call, out)?;
        }
        if self.open_calls.len().saturating_add(self.seen_ids.len()) >= MAX_TOOL_CALLS_PER_ROUND {
            return Err(agent_openai_err!(
                InvalidResponse,
                "provider requested too many tool calls"
            ));
        }
        self.open_calls.push(OpenCall {
            index,
            id: None,
            name: None,
            started: None,
            early_args: String::new(),
            args_bytes: 0,
        });
        Ok(self.open_calls.len().saturating_sub(1))
    }

    fn start_if_ready(
        &mut self,
        position: usize,
        out: &mut VecDeque<ModelEvent>,
    ) -> Result<(), Error> {
        let call = self.open_calls.get_mut(position).ok_or_else(call_lost)?;
        let (false, Some(id), Some(name)) =
            (call.started.is_some(), call.id.as_ref(), call.name.as_ref())
        else {
            return Ok(());
        };
        let call_id = ProviderCallId::try_new(id.as_str()).map_err(invalid_tool_call)?;
        let name = ToolName::try_new(name.as_str()).map_err(invalid_tool_call)?;
        if !self.seen_ids.insert(call_id.clone()) {
            return Err(agent_openai_err!(
                InvalidResponse,
                "provider repeated a tool call id"
            ));
        }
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
        for call in std::mem::take(&mut self.open_calls) {
            end_call(call, out)?;
        }
        Ok(())
    }

    fn finish_round(&mut self, out: &mut VecDeque<ModelEvent>) -> Result<(), Error> {
        self.end_open_calls(out)?;
        let called = !self.seen_ids.is_empty();
        let reason = match self.finish.unwrap_or(FinishReason::Other) {
            FinishReason::ToolUse if !called => {
                return Err(agent_openai_err!(
                    InvalidResponse,
                    "provider finished for tool use without a tool call"
                ));
            }
            // Some servers report a plain stop even after tool calls.
            FinishReason::EndTurn | FinishReason::Other if called => FinishReason::ToolUse,
            reason => reason,
        };
        if let Some(usage) = self.usage.take() {
            out.push_back(ModelEvent::Usage(usage));
        }
        out.push_back(ModelEvent::Finish { reason });
        self.ended = true;
        Ok(())
    }

    fn ensure_not_finished(&self) -> Result<(), Error> {
        if self.finish.is_some() {
            return Err(agent_openai_err!(
                InvalidResponse,
                "provider sent content after finishing"
            ));
        }
        Ok(())
    }
}

fn end_call(call: OpenCall, out: &mut VecDeque<ModelEvent>) -> Result<(), Error> {
    let call_id = call.started.ok_or_else(|| {
        agent_openai_err!(InvalidResponse, "provider tool call has no id or name")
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
    agent_openai_err!(InvalidResponse, "provider tool call is invalid", error)
}

fn call_lost() -> Error {
    agent_openai_err!(Internal, "open tool call is missing")
}
