//! One tool round: each requested call in order, dispatched through the registry only.
use crate::prelude::*;

use std::time::Duration;

use agent::{Tool, ToolContext, ToolOutcome, ToolProgress};
use session::{
    ToolDecision,
    re_exports::{AttemptId, ToolCallId, ToolStatus},
};
use tokio::time::{Instant, sleep_until, timeout_at};

use crate::{
    ApprovalVerdict, ApprovalWait, TurnDelta, TurnFact, TurnPhase, TurnPort,
    convert::tool_status_to_record,
};

use super::{Halt, Run, round::RequestedCall};

/// Offers a tool's live output as ephemeral deltas.
struct DeltaProgress<'a> {
    port: &'a dyn TurnPort,
    tool_call: ToolCallId,
}

impl ToolProgress for DeltaProgress<'_> {
    fn output(&self, chunk: &str) {
        self.port.delta(TurnDelta::ToolOutput {
            tool_call: self.tool_call,
            chunk: chunk.to_owned(),
        });
    }
}

/// How waiting for a running tool ended.
enum Wait {
    Done(Box<Result<ToolOutcome, agent::Error>>),
    Stop,
    Budget,
    HardDeadline,
}

impl Run<'_> {
    pub(super) async fn run_tools(
        &mut self,
        round: u32,
        calls: Vec<RequestedCall>,
    ) -> Result<(), Halt> {
        for call in calls {
            self.run_tool(round, call).await?;
        }
        Ok(())
    }

    async fn run_tool(&mut self, round: u32, call: RequestedCall) -> Result<(), Halt> {
        let tools = self.ports.tools;
        let Some(tool) = tools.get(call.tool_name.as_str()) else {
            return self
                .refuse(
                    call.tool_call,
                    ToolStatus::NotPermitted,
                    "tool does not exist",
                )
                .await;
        };
        match call.decision {
            ToolDecision::NotPermitted => {
                return self
                    .refuse(
                        call.tool_call,
                        ToolStatus::NotPermitted,
                        "tool is not permitted in this mode",
                    )
                    .await;
            }
            ToolDecision::NeedsApproval => {
                self.phase(round, TurnPhase::AwaitingApproval);
                match self.wait_for_approval(&call).await? {
                    ApprovalVerdict::Approved => {}
                    ApprovalVerdict::Denied { reason } => {
                        let text = reason.unwrap_or_else(|| "the user denied this call".to_owned());
                        return self.refuse(call.tool_call, ToolStatus::Denied, &text).await;
                    }
                    ApprovalVerdict::TimedOut => {
                        return self
                            .refuse(
                                call.tool_call,
                                ToolStatus::ApprovalTimedOut,
                                "approval timed out",
                            )
                            .await;
                    }
                }
            }
            ToolDecision::AutoAllowed | ToolDecision::RuleAllowed(_) => {}
        }
        let deadline = tool
            .descriptor()
            .deadlines()
            .default_deadline()
            .min(self.spec.config.parts().tool_deadline_max);
        let attempt = AttemptId::random().map_err(|source| {
            Halt::from_error(
                turn_engine_err!(Entropy, "no attempt id", source),
                &self.cancel,
            )
        })?;
        let started = self
            .race(self.ports.port.commit(TurnFact::ToolCallStarted {
                tool_call: call.tool_call,
                attempt,
                deadline,
            }))
            .await?;
        match started.map_err(|error| (error.kind(), error)) {
            Ok(()) => {}
            Err((ErrorKind::WorkspaceBusy, _)) => {
                let text = "the workspace stayed busy";
                return self
                    .refuse(call.tool_call, ToolStatus::WorkspaceBusy, text)
                    .await;
            }
            Err((ErrorKind::ResourceBusy, _)) => {
                let text = "a resource stayed busy";
                return self
                    .refuse(call.tool_call, ToolStatus::ResourceBusy, text)
                    .await;
            }
            Err((_, error)) => return Err(Halt::from_error(error, &self.cancel)),
        }
        self.phase(round, TurnPhase::RunningTool);
        self.execute(tool, call, deadline).await
    }

    /// Waits without the budget running; only the token ends the wait early.
    async fn wait_for_approval(&mut self, call: &RequestedCall) -> Result<ApprovalVerdict, Halt> {
        let wait = ApprovalWait {
            tool_call: call.tool_call,
            tool_name: call.tool_name.clone(),
            effects: call.effects,
            args: call.args.clone(),
        };
        let started = Instant::now();
        let verdict = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Err(Halt::Stop),
            verdict = self.ports.port.await_approval(wait) => verdict,
        };
        let waited = started.elapsed();
        self.paused += waited;
        self.budget_deadline += waited;
        verdict.map_err(|error| Halt::from_error(error, &self.cancel))
    }

    async fn execute(
        &mut self,
        tool: &dyn Tool,
        call: RequestedCall,
        deadline: Duration,
    ) -> Result<(), Halt> {
        let parts = *self.spec.config.parts();
        let tool_call = call.tool_call;
        let token = self.cancel.child();
        let progress = DeltaProgress {
            port: self.ports.port,
            tool_call,
        };
        let context = ToolContext::new(
            self.spec.session_id,
            self.ports.workspace,
            self.ports.blobs,
            &progress,
            token.clone(),
            std::time::Instant::now() + deadline,
        );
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
        match wait {
            Wait::Done(done) => match *done {
                // A tool that ended because of a Stop still gets its outcome recorded.
                Ok(outcome) if self.cancel.is_cancelled() => {
                    let drain = Instant::now() + parts.stop_drain_deadline;
                    self.drain_deadline.get_or_insert(drain);
                    self.commit_closing(completed(tool_call, outcome, started.elapsed()))
                        .await;
                    Err(Halt::Stop)
                }
                Ok(outcome) => {
                    self.commit(completed(tool_call, outcome, started.elapsed()))
                        .await
                }
                Err(error) => Err(self.tool_failed(tool_call, error, started).await),
            },
            // Dropping the future is the hard stop; the executor's kill-on-drop reaps.
            Wait::HardDeadline => {
                drop(invocation);
                let outcome =
                    ToolOutcome::new(agent::ToolStatus::TimedOut, "tool exceeded its deadline");
                self.commit(completed(tool_call, outcome, started.elapsed()))
                    .await
            }
            Wait::Stop | Wait::Budget => {
                token.cancel();
                let drain = Instant::now() + parts.stop_drain_deadline;
                self.drain_deadline = Some(drain);
                match timeout_at(drain, &mut invocation).await {
                    Ok(Ok(outcome)) => {
                        drop(invocation);
                        let fact = completed(tool_call, outcome, started.elapsed());
                        self.commit_closing(fact).await;
                    }
                    Ok(Err(_cancelled)) => {}
                    Err(_elapsed) => self.drain_timed_out = true,
                }
                Err(match wait {
                    Wait::Stop => Halt::Stop,
                    _ => Halt::budget(),
                })
            }
        }
    }

    /// A tool error the model cannot act on fails the turn; the call is closed first.
    async fn tool_failed(
        &self,
        tool_call: ToolCallId,
        error: agent::Error,
        started: Instant,
    ) -> Halt {
        let halt = Halt::from_error(Error::from_agent(error), &self.cancel);
        if let Halt::Fail(failure) = &halt {
            let text = failure.message.as_str().to_owned();
            let status = agent::ToolStatus::Error {
                message: text.clone(),
            };
            self.commit_closing(TurnFact::ToolCallCompleted {
                tool_call,
                status: ToolStatus::Error,
                outcome: ToolOutcome::new(status, text),
                duration: Some(started.elapsed()),
            })
            .await;
        }
        halt
    }

    /// Ends a call that never ran; the model reads the text and the turn continues.
    async fn refuse(
        &self,
        tool_call: ToolCallId,
        status: ToolStatus,
        text: &str,
    ) -> Result<(), Halt> {
        let outcome = ToolOutcome::new(
            agent::ToolStatus::Error {
                message: text.to_owned(),
            },
            text,
        );
        self.commit(TurnFact::ToolCallCompleted {
            tool_call,
            status,
            outcome,
            duration: None,
        })
        .await
    }
}

fn completed(tool_call: ToolCallId, outcome: ToolOutcome, duration: Duration) -> TurnFact {
    TurnFact::ToolCallCompleted {
        tool_call,
        status: tool_status_to_record(outcome.status()),
        outcome,
        duration: Some(duration),
    }
}
