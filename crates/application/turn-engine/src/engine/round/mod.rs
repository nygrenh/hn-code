//! One provider round: the stream under its deadlines, blocks, and tool requests.
use crate::prelude::*;

use std::{collections::HashMap, time::Duration};

use agent::{
    ChatRequest, MAX_TOOL_ARGS_BYTES, ModelEvent, ProviderCallId, ReplayState, ServedModel,
    ServedProvider, ToolArgs, ToolName,
};
use futures_util::StreamExt;
use session::re_exports::{FailureClass, FinishReason, ModelCallStatus, ToolCallId, Usage};
use tokio::time::{Instant, sleep_until};

use crate::{
    MAX_DELTA_BYTES, TurnDelta, TurnFact, TurnPhase, UsageSample,
    chunk::text_pieces,
    convert::{finish_to_record, usage_to_record},
};

use super::{Halt, Run};

mod blocks;

// Per-call bookkeeping charged on top of the id and name bytes.
const CALL_OVERHEAD: usize = 128;

/// A tool call the stream announced.
struct PendingCall {
    tool_call: ToolCallId,
    provider_call_id: ProviderCallId,
    tool_name: ToolName,
    args: String,
    ended: bool,
}

/// A complete tool call of a finished round, not yet requested durably.
pub(super) struct ModelCall {
    pub(super) tool_call: ToolCallId,
    pub(super) provider_call_id: ProviderCallId,
    pub(super) tool_name: ToolName,
    pub(super) args: ToolArgs,
}

/// What a finished round leaves for the loop.
pub(super) struct RoundEnd {
    pub(super) finish: FinishReason,
    pub(super) calls: Vec<ModelCall>,
    pub(super) usage: Usage,
    pub(super) sample: Option<UsageSample>,
}

/// Progress of one stream.
struct Stream {
    round: u32,
    started: Instant,
    first_event: Option<Duration>,
    streaming: bool,
    // Issuance order; `by_id` maps a provider id to its slot.
    calls: Vec<PendingCall>,
    by_id: HashMap<ProviderCallId, usize>,
    call_bytes: usize,
    args_bytes: usize,
    // Calls cut off before their id and name.
    cut_calls: usize,
    usage: Usage,
    usage_seen: bool,
    served: Option<(ServedModel, Option<ServedProvider>)>,
    replay: Option<ReplayState>,
}

impl Stream {
    fn served_model(&self) -> Option<ServedModel> {
        self.served.as_ref().map(|(model, _)| model.clone())
    }

    fn served_provider(&self) -> Option<ServedProvider> {
        self.served
            .as_ref()
            .and_then(|(_, provider)| provider.clone())
    }
}

/// How one stream poll ended.
enum Poll {
    Event(Result<ModelEvent, agent::Error>),
    Closed,
    TimedOut(&'static str),
}

impl Run<'_> {
    pub(super) async fn run_round(&mut self, request: ChatRequest) -> Result<RoundEnd, Halt> {
        let round = request.call().round();
        let context_bytes = u64::try_from(request.input_bytes()).unwrap_or(u64::MAX);
        let parts = *self.spec.config.parts();
        let provider = self.ports.provider;
        let started = Instant::now();
        let call_deadline = started + parts.provider_call_max;
        let mut wait_until = started + parts.provider_first_event;
        let mut state = Stream {
            round,
            started,
            first_event: None,
            streaming: false,
            calls: Vec::new(),
            by_id: HashMap::new(),
            call_bytes: 0,
            args_bytes: 0,
            cut_calls: 0,
            usage: Usage::default(),
            usage_seen: false,
            served: None,
            replay: None,
        };
        self.phase(round, TurnPhase::WaitingForModel);
        let mut stream = provider.stream(request, self.cancel.clone());
        let finish = loop {
            let deadline = wait_until.min(call_deadline);
            let which = if deadline == call_deadline {
                "provider call exceeded its deadline"
            } else if state.first_event.is_none() {
                "provider sent no first event in time"
            } else {
                "provider stream stayed idle too long"
            };
            let polled = self
                .race(async {
                    tokio::select! {
                        biased;
                        event = stream.next() => event.map_or(Poll::Closed, Poll::Event),
                        () = sleep_until(deadline) => Poll::TimedOut(which),
                    }
                })
                .await?;
            let halt = match polled {
                Poll::Event(Ok(event)) => {
                    if state.first_event.is_none() {
                        state.first_event = Some(started.elapsed());
                    }
                    if !state.streaming
                        && matches!(
                            event,
                            ModelEvent::TextDelta { .. }
                                | ModelEvent::ThinkingDelta { .. }
                                | ModelEvent::ToolCallStart { .. }
                        )
                    {
                        state.streaming = true;
                        self.phase(round, TurnPhase::Streaming);
                    }
                    match self.handle_event(&mut state, event).await {
                        Ok(Some(finish)) => break finish,
                        Ok(None) => {
                            wait_until = Instant::now() + parts.provider_idle;
                            continue;
                        }
                        Err(halt) => halt,
                    }
                }
                Poll::Event(Err(error)) => Halt::from_error(Error::from_agent(error), &self.cancel),
                Poll::Closed => Halt::invalid_response("provider stream ended without a finish"),
                Poll::TimedOut(message) => Halt::fail(FailureClass::ProviderTimeout, message),
            };
            drop(stream);
            return Err(self.close_failed(&state, halt).await);
        };
        drop(stream);
        let reason = finish_to_record(finish);
        if reason != FinishReason::ToolUse {
            self.note_dropped_calls(&mut state, reason).await?;
        }
        let calls = Self::take_calls(&mut state, reason)?;
        self.commit(TurnFact::RoundCompleted {
            round,
            status: ModelCallStatus::Ok,
            intent_count: u32::try_from(calls.len()).map_err(|_error| {
                Halt::invalid_response("too many representable provider intents")
            })?,
            finish_reason: Some(reason),
            error_class: None,
            usage: state.usage,
            latency: started.elapsed(),
            first_event: state.first_event,
            served_model: state.served_model(),
            served_provider: state.served_provider(),
            replay: state.replay.take(),
        })
        .await?;
        Ok(RoundEnd {
            finish: reason,
            calls,
            usage: state.usage,
            sample: (state.usage.input > 0).then_some(UsageSample {
                context_bytes,
                input_tokens: state.usage.input,
            }),
        })
    }

    pub(super) fn phase(&self, round: u32, phase: TurnPhase) {
        self.ports.port.delta(TurnDelta::Phase { round, phase });
    }

    /// Records the failed call. After a Stop or spent budget the completion closes it.
    async fn close_failed(&self, state: &Stream, halt: Halt) -> Halt {
        let Halt::Fail(failure) = &halt else {
            return halt;
        };
        let status = match failure.class {
            FailureClass::TurnBudgetExceeded => return halt,
            FailureClass::ProviderTimeout => ModelCallStatus::TimedOut,
            _ => ModelCallStatus::Error,
        };
        self.commit_closing(TurnFact::RoundCompleted {
            round: state.round,
            status,
            intent_count: 0,
            finish_reason: None,
            error_class: Some(failure.class),
            usage: state.usage,
            latency: state.started.elapsed(),
            first_event: state.first_event,
            served_model: state.served_model(),
            served_provider: state.served_provider(),
            replay: None,
        })
        .await;
        halt
    }

    /// Applies one event; returns the finish reason on `Finish`.
    async fn handle_event(
        &mut self,
        state: &mut Stream,
        event: ModelEvent,
    ) -> Result<Option<agent::FinishReason>, Halt> {
        match event {
            ModelEvent::BlockStart { index, kind } => {
                self.close_block().await?;
                self.open_block(state.round, index, kind).await?;
            }
            ModelEvent::TextDelta { index, text } => {
                self.append(state.round, index, agent::BlockKind::Text, &text)
                    .await?;
            }
            ModelEvent::ThinkingDelta { index, text } => {
                self.append(state.round, index, agent::BlockKind::Thinking, &text)
                    .await?;
            }
            ModelEvent::ToolCallStart { call_id, name } => {
                self.close_block().await?;
                self.start_call(state, call_id, name)?;
            }
            ModelEvent::ToolArgsDelta { call_id, json } => {
                state.args_bytes = state.args_bytes.saturating_add(json.len());
                if state.args_bytes > MAX_TOOL_ARGS_BYTES {
                    return Err(Halt::invalid_response(
                        "tool arguments of a round are too large",
                    ));
                }
                let call = open_call(state, &call_id)?;
                call.args.push_str(&json);
                let tool_call = call.tool_call;
                for piece in text_pieces(&json, MAX_DELTA_BYTES) {
                    let json = piece.to_owned();
                    self.ports
                        .port
                        .delta(TurnDelta::ToolArgs { tool_call, json });
                }
            }
            ModelEvent::ToolCallEnd { call_id } => open_call(state, &call_id)?.ended = true,
            ModelEvent::ToolCallCut => {
                self.close_block().await?;
                state.cut_calls = state.cut_calls.saturating_add(1);
            }
            ModelEvent::Served { model, provider } => {
                if state.served.is_some() || state.usage_seen {
                    return Err(Halt::invalid_response(
                        "provider reported the served model out of order",
                    ));
                }
                state.served = Some((model, provider));
            }
            ModelEvent::ReplayState(replay) => {
                if state.replay.is_some() || state.usage_seen {
                    return Err(Halt::invalid_response(
                        "provider sent replay state out of order",
                    ));
                }
                if self.ports.provider.capabilities().replay_format != Some(replay.format()) {
                    return Err(Halt::invalid_response(
                        "provider sent replay state in an undeclared format",
                    ));
                }
                state.replay = Some(replay);
            }
            ModelEvent::Usage(usage) => {
                if state.usage_seen {
                    return Err(Halt::invalid_response("provider repeated the usage"));
                }
                self.close_block().await?;
                state.usage_seen = true;
                state.usage = usage_to_record(usage);
            }
            ModelEvent::Finish { reason } => {
                self.close_block().await?;
                let cut = matches!(
                    reason,
                    agent::FinishReason::MaxTokens | agent::FinishReason::ContentFilter
                );
                if !cut && (state.cut_calls > 0 || state.calls.iter().any(|call| !call.ended)) {
                    return Err(Halt::invalid_response("provider left a tool call open"));
                }
                if reason == agent::FinishReason::ToolUse && state.calls.is_empty() {
                    return Err(Halt::invalid_response(
                        "provider finished for tool use without a tool call",
                    ));
                }
                return Ok(Some(reason));
            }
        }
        Ok(None)
    }

    /// Tells the user and the model that the round's tool calls never ran.
    async fn note_dropped_calls(
        &mut self,
        state: &mut Stream,
        reason: FinishReason,
    ) -> Result<(), Halt> {
        let dropped = state.calls.len().saturating_add(state.cut_calls);
        if dropped == 0 {
            return Ok(());
        }
        // Replay state of dropped calls would not match the stored round.
        state.replay = None;
        let why = match reason {
            FinishReason::MaxTokens => "the response reached its output limit",
            FinishReason::ContentFilter => "the provider's content filter stopped the response",
            _ => "the response ended without asking to run them",
        };
        let text = format!("[Tool calls dropped: {dropped}. Nothing ran, because {why}.]");
        let index = agent::BlockIndex::new(0);
        self.open_block(state.round, index, agent::BlockKind::Text)
            .await?;
        self.append(state.round, index, agent::BlockKind::Text, &text)
            .await?;
        self.close_block().await
    }

    fn start_call(
        &self,
        state: &mut Stream,
        provider_call_id: ProviderCallId,
        tool_name: ToolName,
    ) -> Result<(), Halt> {
        if state.by_id.contains_key(&provider_call_id) {
            return Err(Halt::invalid_response("provider repeated a tool call id"));
        }
        // Cumulative and checked: the call set is bounded by bytes, not count.
        let charge = CALL_OVERHEAD
            .saturating_add(provider_call_id.as_str().len().saturating_mul(2))
            .saturating_add(tool_name.as_str().len());
        state.call_bytes = state
            .call_bytes
            .checked_add(charge)
            .filter(|total| *total <= MAX_TOOL_ARGS_BYTES)
            .ok_or_else(|| Halt::invalid_response("tool calls of a round are too large"))?;
        let tool_call = ToolCallId::random().map_err(|source| {
            Halt::from_error(
                turn_engine_err!(Entropy, "no tool call id", source),
                &self.cancel,
            )
        })?;
        state
            .by_id
            .insert(provider_call_id.clone(), state.calls.len());
        state.calls.push(PendingCall {
            tool_call,
            provider_call_id,
            tool_name,
            args: String::new(),
            ended: false,
        });
        Ok(())
    }

    /// Validates the calls of a `tool_use` finish for the tool round.
    ///
    /// Other finish reasons drop calls unrun: their arguments may be cut short.
    fn take_calls(state: &mut Stream, reason: FinishReason) -> Result<Vec<ModelCall>, Halt> {
        if reason != FinishReason::ToolUse {
            return Ok(Vec::new());
        }
        state.by_id.clear();
        std::mem::take(&mut state.calls)
            .into_iter()
            .map(|call| {
                let args = ToolArgs::try_new(call.args).map_err(|_too_large| {
                    Halt::invalid_response("tool arguments of a round are too large")
                })?;
                Ok(ModelCall {
                    tool_call: call.tool_call,
                    provider_call_id: call.provider_call_id,
                    tool_name: call.tool_name,
                    args,
                })
            })
            .collect()
    }
}

fn open_call<'a>(
    state: &'a mut Stream,
    call_id: &ProviderCallId,
) -> Result<&'a mut PendingCall, Halt> {
    let position = state.by_id.get(call_id).copied();
    position
        .and_then(|position| state.calls.get_mut(position))
        .filter(|call| !call.ended)
        .ok_or_else(|| Halt::invalid_response("provider event names no open tool call"))
}
