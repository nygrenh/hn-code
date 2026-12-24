//! One request for a summary: the stream under its deadlines, and what it cost.
use crate::prelude::*;

use std::time::Duration;

use agent::{ChatRequest, ModelEvent, ModelProvider, ServedModel, ServedProvider};
use futures_util::StreamExt;
use runtime_base::CancellationToken;
use session::re_exports::{BoundedText, FailureClass, Usage};
use tokio::time::{Instant, sleep_until};

use crate::{context::MAX_USER_TEXT_BYTES, convert::usage_to_record, engine::Halt};

use super::instruction::{Unusable, has_headings};

/// What the requests of a run cost so far.
#[derive(Clone, Debug, Default)]
pub(super) struct Spent {
    pub(super) requests: u16,
    pub(super) usage: Usage,
    pub(super) served: Option<(ServedModel, Option<ServedProvider>)>,
}

impl Spent {
    pub(super) fn served_model(&self) -> Option<BoundedText<128>> {
        let served = self.served.as_ref();
        served.map(|(model, _)| BoundedText::truncated(model.as_str()))
    }

    pub(super) fn served_provider(&self) -> Option<BoundedText<64>> {
        let served = self.served.as_ref();
        served
            .and_then(|(_, provider)| provider.as_ref())
            .map(|provider| BoundedText::truncated(provider.as_str()))
    }
}

/// The time limits of one request.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    /// Request sent to first event.
    pub(super) first_event_max: Duration,
    /// Gap between events.
    pub(super) idle: Duration,
    /// First event to the end.
    pub(super) call_max: Duration,
    /// When the whole summary must be written.
    pub(super) deadline: Instant,
}

/// Whether an answer is a summary.
pub(super) type Answer = Result<String, Unusable>;

/// Sends `request` and reads its answer to the end. A tool call in it never runs.
pub(super) async fn ask(
    provider: &dyn ModelProvider,
    request: ChatRequest,
    limits: Limits,
    cancel: &CancellationToken,
    spent: &mut Spent,
) -> Result<Answer, Halt> {
    spent.requests = spent.requests.saturating_add(1);
    let started = Instant::now();
    let mut end = limits.deadline;
    let mut wait_until = started + limits.first_event_max;
    let mut answered = false;
    let mut stream = provider.stream(request, cancel.clone());
    let mut text = String::new();
    let mut called = false;
    let before = spent.usage;
    let finish = loop {
        let event = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Halt::Stop),
            event = stream.next() => event,
            () = sleep_until(wait_until.min(end)) => {
                return Err(Halt::fail(
                    FailureClass::ProviderTimeout,
                    "the model took too long to write the summary",
                ));
            }
        };
        wait_until = Instant::now() + limits.idle;
        if !answered {
            answered = true;
            end = end.min(Instant::now() + limits.call_max);
        }
        match event {
            Some(Ok(ModelEvent::TextDelta { text: more, .. })) => {
                if text.len().saturating_add(more.len()) > MAX_USER_TEXT_BYTES {
                    return Ok(Err(Unusable::Cut));
                }
                text.push_str(&more);
            }
            Some(Ok(ModelEvent::ToolCallStart { .. } | ModelEvent::ToolCallCut)) => called = true,
            Some(Ok(ModelEvent::Usage(usage))) => {
                spent.usage = before.saturating_add(usage_to_record(usage));
            }
            Some(Ok(ModelEvent::Served { model, provider })) => {
                spent.served = Some((model, provider));
            }
            Some(Ok(ModelEvent::Finish { reason })) => break reason,
            Some(Ok(_)) => {}
            Some(Err(error)) => return Err(Halt::from_error(Error::from_agent(error), cancel)),
            None => {
                return Err(Halt::invalid_response(
                    "provider stream ended without a finish",
                ));
            }
        }
    };
    Ok(match finish {
        agent::FinishReason::MaxTokens => Err(Unusable::Cut),
        agent::FinishReason::ContentFilter => Err(Unusable::Blocked),
        agent::FinishReason::ToolUse => Err(Unusable::CalledTool),
        _ if called => Err(Unusable::CalledTool),
        agent::FinishReason::Other => Err(Unusable::Unfinished),
        agent::FinishReason::EndTurn if text.trim().is_empty() => Err(Unusable::Empty),
        agent::FinishReason::EndTurn if !has_headings(&text) => Err(Unusable::NoHeadings),
        agent::FinishReason::EndTurn => Ok(text.trim().to_owned()),
    })
}
