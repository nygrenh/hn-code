//! One provider round: the stream under its deadlines, blocks, and tool requests.
use crate::prelude::*;

use std::time::Duration;

use agent::{ChatRequest, MAX_TOOL_ARGS_BYTES, ModelEvent, ProviderCallId, ToolArgs, ToolName};
use futures_util::StreamExt;
use session::{
    ToolDecision,
    re_exports::{EffectSet, FailureClass, FinishReason, ModelCallStatus, ToolCallId, Usage},
};
use tokio::time::{Instant, sleep_until};

use crate::{
    TurnDelta, TurnFact, TurnPhase, UsageSample,
    convert::{finish_to_record, usage_to_record},
    effect_set_to_record,
};

use super::{Halt, Run};

mod blocks;

/// A tool call the stream announced.
struct PendingCall {
    tool_call: ToolCallId,
    provider_call_id: ProviderCallId,
    tool_name: ToolName,
    args: String,
    ended: bool,
}

/// A durably requested tool call, ready for the tool round.
pub(super) struct RequestedCall {
    pub(super) tool_call: ToolCallId,
    pub(super) tool_name: ToolName,
    pub(super) effects: EffectSet,
    pub(super) args: ToolArgs,
    pub(super) decision: ToolDecision,
}

/// What a finished round leaves for the loop.
pub(super) struct RoundEnd {
    pub(super) finish: FinishReason,
    pub(super) calls: Vec<RequestedCall>,
    pub(super) sample: Option<UsageSample>,
}

/// Progress of one stream.
struct Stream {
    round: u32,
    started: Instant,
    first_event: Option<Duration>,
    calls: Vec<PendingCall>,
    args_bytes: usize,
    usage: Usage,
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
            calls: Vec::new(),
            args_bytes: 0,
            usage: Usage::default(),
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
        let calls = self.request_calls(&mut state, reason).await?;
        self.commit(TurnFact::RoundCompleted {
            round,
            status: ModelCallStatus::Ok,
            finish_reason: Some(reason),
            error_class: None,
            usage: state.usage,
            latency: started.elapsed(),
            first_event: state.first_event,
        })
        .await?;
        Ok(RoundEnd {
            finish: reason,
            calls,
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
            finish_reason: None,
            error_class: Some(failure.class),
            usage: state.usage,
            latency: state.started.elapsed(),
            first_event: state.first_event,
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
                self.ports
                    .port
                    .delta(TurnDelta::ToolArgs { tool_call, json });
            }
            ModelEvent::ToolCallEnd { call_id } => open_call(state, &call_id)?.ended = true,
            ModelEvent::Usage(usage) => {
                self.close_block().await?;
                state.usage = usage_to_record(usage);
            }
            ModelEvent::Finish { reason } => {
                self.close_block().await?;
                if state.calls.iter().any(|call| !call.ended) {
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

    fn start_call(
        &self,
        state: &mut Stream,
        provider_call_id: ProviderCallId,
        tool_name: ToolName,
    ) -> Result<(), Halt> {
        if state.calls.len() >= self.spec.config.parts().max_tool_calls_per_round {
            return Err(Halt::invalid_response(
                "round requested too many tool calls",
            ));
        }
        if state
            .calls
            .iter()
            .any(|call| call.provider_call_id == provider_call_id)
        {
            return Err(Halt::invalid_response("provider repeated a tool call id"));
        }
        let tool_call = ToolCallId::random().map_err(|source| {
            Halt::from_error(
                turn_engine_err!(Entropy, "no tool call id", source),
                &self.cancel,
            )
        })?;
        state.calls.push(PendingCall {
            tool_call,
            provider_call_id,
            tool_name,
            args: String::new(),
            ended: false,
        });
        Ok(())
    }

    /// Requests calls durably before the round closes, deciding each by policy.
    ///
    /// Other finish reasons drop calls unrun: their arguments may be cut short.
    async fn request_calls(
        &self,
        state: &mut Stream,
        reason: FinishReason,
    ) -> Result<Vec<RequestedCall>, Halt> {
        if reason != FinishReason::ToolUse {
            return Ok(Vec::new());
        }
        let mut requested = Vec::with_capacity(state.calls.len());
        for (ordinal, call) in (0_u32..).zip(std::mem::take(&mut state.calls)) {
            let args = ToolArgs::try_new(call.args).map_err(|_too_large| {
                Halt::invalid_response("tool arguments of a round are too large")
            })?;
            let effects = self.declared_effects(&call.tool_name);
            let policy = self.guard(self.ports.port.read_policy()).await?;
            let decision = policy.evaluate_call(
                self.spec.mode,
                call.tool_name.as_str(),
                effects,
                // Argv and path matchers need per-tool argument extraction (P4).
                &session::ToolArgs::default(),
            );
            self.commit(TurnFact::ToolCallRequested {
                tool_call: call.tool_call,
                round: state.round,
                ordinal,
                provider_call_id: call.provider_call_id,
                tool_name: call.tool_name.clone(),
                effects,
                args: args.clone(),
                decision,
            })
            .await?;
            requested.push(RequestedCall {
                tool_call: call.tool_call,
                tool_name: call.tool_name,
                effects,
                args,
                decision,
            });
        }
        Ok(requested)
    }

    // A tool outside the registry counts as external, the safe default.
    fn declared_effects(&self, name: &ToolName) -> EffectSet {
        let effects = self.ports.tools.get(name.as_str()).map_or_else(
            || agent::EffectSet::from(agent::Effect::External),
            |tool| tool.descriptor().effects(),
        );
        effect_set_to_record(effects)
    }
}

fn open_call<'a>(
    state: &'a mut Stream,
    call_id: &ProviderCallId,
) -> Result<&'a mut PendingCall, Halt> {
    state
        .calls
        .iter_mut()
        .find(|call| call.provider_call_id == *call_id && !call.ended)
        .ok_or_else(|| Halt::invalid_response("provider event names no open tool call"))
}
