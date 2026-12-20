//! Running one permitted call under its deadline, the budget and the Stop token.
use crate::prelude::*;

use std::time::Duration;

use agent::{ToolContext, ToolOutcome};
use session::re_exports::{Effects, ToolCallId, ToolStatus};
use tokio::time::{Instant, sleep_until, timeout_at};

use crate::{OpenToolCall, TurnFact, convert::tool_status_to_record};

use super::{
    super::{Halt, Run},
    Permitted, changes_world, partial_effects,
    progress::DeltaProgress,
};

/// How waiting for a running tool ended.
enum Wait {
    Done(Box<Result<ToolOutcome, agent::Error>>),
    Stop,
    Budget,
    HardDeadline,
}

impl Run<'_> {
    pub(super) async fn execute(&mut self, permitted: Permitted<'_>) -> Result<(), Halt> {
        let Permitted {
            call,
            tool,
            deadline,
        } = permitted;
        let parts = *self.spec.config.parts();
        let tool_call = call.tool_call;
        let effects = tool.descriptor().effects();
        let spool = match self.guard(self.ports.port.open_spool(tool_call)).await {
            Ok(spool) => spool,
            Err(halt) => {
                if matches!(halt, Halt::Fail(_)) {
                    let text = "output spool is unavailable";
                    self.close(closing_error(tool_call, text, None, Effects::None))
                        .await;
                }
                return Err(halt);
            }
        };
        let progress = DeltaProgress::new(self.ports.port, tool_call);
        let token = self.cancel.child();
        let context = ToolContext::new(
            self.spec.session_id,
            tool_call,
            self.ports.tool_ports.clone(),
            spool.as_ref(),
            &progress,
            token.clone(),
            std::time::Instant::now() + deadline,
        );
        let invoked = if changes_world(effects) {
            Effects::Possible
        } else {
            Effects::None
        };
        self.open_tool = Some(OpenToolCall {
            tool_call,
            partial_effects: invoked,
        });
        let started = Instant::now();
        let hard_deadline = started + deadline + parts.tool_kill_grace;
        let mut invocation = tool.invoke(context, call.args);
        let wait = tokio::select! {
            biased;
            result = &mut invocation => Wait::Done(Box::new(result)),
            () = self.cancel.cancelled() => Wait::Stop,
            () = sleep_until(self.budget_deadline) => Wait::Budget,
            () = sleep_until(hard_deadline) => Wait::HardDeadline,
        };
        let completed = |outcome: ToolOutcome| TurnFact::ToolCallCompleted {
            tool_call,
            status: tool_status_to_record(outcome.status()),
            partial_effects: partial_effects(effects, outcome.status()),
            outcome,
            duration: Some(started.elapsed()),
        };
        match wait {
            Wait::Done(done) => {
                drop(invocation);
                progress.flush();
                match *done {
                    // A tool that ended because of a Stop still gets its outcome recorded.
                    Ok(outcome) if self.cancel.is_cancelled() => {
                        let drain = Instant::now() + parts.stop_drain_deadline;
                        self.drain_deadline.get_or_insert(drain);
                        self.close(completed(outcome)).await;
                        Err(Halt::Stop)
                    }
                    Ok(outcome) => self.complete(completed(outcome)).await,
                    Err(error) => {
                        let halt = Halt::from_error(Error::from_agent(error), &self.cancel);
                        if let Halt::Fail(failure) = &halt {
                            let text = failure.message.as_str().to_owned();
                            let elapsed = Some(started.elapsed());
                            self.close(closing_error(tool_call, &text, elapsed, invoked))
                                .await;
                        }
                        Err(halt)
                    }
                }
            }
            // Dropping the future is the hard stop; the executor's kill-on-drop reaps.
            Wait::HardDeadline => {
                drop(invocation);
                progress.flush();
                let outcome =
                    ToolOutcome::new(agent::ToolStatus::TimedOut, "tool exceeded its deadline");
                self.complete(completed(outcome)).await
            }
            Wait::Stop | Wait::Budget => {
                token.cancel();
                let drain = Instant::now() + parts.stop_drain_deadline;
                self.drain_deadline = Some(drain);
                match timeout_at(drain, &mut invocation).await {
                    Ok(Ok(outcome)) => {
                        drop(invocation);
                        progress.flush();
                        self.close(completed(outcome)).await;
                    }
                    Ok(Err(_failed)) => {}
                    Err(_elapsed) => self.drain_timed_out = true,
                }
                Err(match wait {
                    Wait::Stop => Halt::Stop,
                    _ => Halt::budget(),
                })
            }
        }
    }

    /// Commits a completion the turn continues after.
    async fn complete(&mut self, fact: TurnFact) -> Result<(), Halt> {
        self.commit(fact).await?;
        self.open_tool = None;
        Ok(())
    }

    /// Commits a completion on a path already ending.
    async fn close(&mut self, fact: TurnFact) {
        if self.commit_closing(fact).await {
            self.open_tool = None;
        }
    }
}

fn closing_error(
    tool_call: ToolCallId,
    text: &str,
    duration: Option<Duration>,
    partial_effects: Effects,
) -> TurnFact {
    let status = agent::ToolStatus::Error {
        message: text.to_owned(),
    };
    TurnFact::ToolCallCompleted {
        tool_call,
        status: ToolStatus::Error,
        outcome: ToolOutcome::new(status, text),
        duration,
        partial_effects,
    }
}
