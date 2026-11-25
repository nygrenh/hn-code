//! One tool round: each call in order, decided by policy, dispatched through the registry.
use crate::prelude::*;

use std::time::Duration;

use agent::{Effect, Tool, ToolOutcome};
use session::{
    ToolDecision,
    re_exports::{ApprovalId, AttemptId, Effects, ToolCallId, ToolStatus},
};
use tokio::time::Instant;

use crate::{ApprovalVerdict, OpenToolCall, TurnFact, TurnPhase, effect_set_to_record};

use super::{Halt, Run, round::ModelCall};

mod execute;
mod progress;

/// A call that may run, with what its execution needs.
struct Permitted<'t> {
    call: ModelCall,
    tool: &'t dyn Tool,
    deadline: Duration,
}

impl<'a> Run<'a> {
    pub(super) async fn run_tools(
        &mut self,
        round: u32,
        calls: Vec<ModelCall>,
    ) -> Result<(), Halt> {
        for (ordinal, call) in (0_u32..).zip(calls) {
            self.run_tool(round, ordinal, call).await?;
        }
        Ok(())
    }

    async fn run_tool(&mut self, round: u32, ordinal: u32, call: ModelCall) -> Result<(), Halt> {
        let tools = self.ports.tools;
        // The registry is authoritative; a name it lacks or that was not offered never runs.
        let tool = tools
            .get(call.tool_name.as_str())
            .filter(|_| self.offered.contains(&call.tool_name));
        let effects = tool.map_or_else(
            || agent::EffectSet::from(Effect::External),
            |tool| tool.descriptor().effects(),
        );
        let decision = match tool {
            Some(tool) => self.decide(tool, &call).await?,
            None => ToolDecision::NotPermitted,
        };
        self.commit(TurnFact::ToolCallRequested {
            tool_call: call.tool_call,
            round,
            ordinal,
            provider_call_id: call.provider_call_id.clone(),
            tool_name: call.tool_name.clone(),
            effects: effect_set_to_record(effects),
            args: call.args.clone(),
            decision,
        })
        .await?;
        self.open_tool = Some(OpenToolCall {
            tool_call: call.tool_call,
            partial_effects: Effects::None,
        });
        let Some(tool) = tool else {
            let text = if tools.get(call.tool_name.as_str()).is_some() {
                "tool is not available in this turn".to_owned()
            } else {
                format!("tool `{}` does not exist", call.tool_name.as_str())
            };
            return self
                .refuse(call.tool_call, ToolStatus::NotPermitted, &text)
                .await;
        };
        match decision {
            ToolDecision::NotPermitted => {
                let text = "tool is not permitted in this mode";
                return self
                    .refuse(call.tool_call, ToolStatus::NotPermitted, text)
                    .await;
            }
            ToolDecision::NeedsApproval => {
                if let Some((status, text)) = self.approve(round, &call, effects).await? {
                    return self.refuse(call.tool_call, status, &text).await;
                }
            }
            ToolDecision::AutoAllowed | ToolDecision::RuleAllowed(_) => {}
        }
        let deadline = tool
            .requested_deadline(&call.args)
            .unwrap_or_else(|| tool.descriptor().deadlines().default_deadline())
            .min(self.spec.config.parts().tool_deadline_max);
        let tool_call = call.tool_call;
        if let Some((status, text)) = self.start(tool_call, deadline).await? {
            return self.refuse(tool_call, status, text).await;
        }
        self.phase(round, TurnPhase::RunningTool);
        self.execute(Permitted {
            call,
            tool,
            deadline,
        })
        .await
    }

    /// Reads the policy now, so a rule remembered for an earlier call applies.
    async fn decide(&self, tool: &dyn Tool, call: &ModelCall) -> Result<ToolDecision, Halt> {
        let policy = self.guard(self.ports.port.read_policy()).await?;
        let subject = tool.policy_subject(&call.args);
        let args = session::ToolArgs {
            argv: subject.argv(),
            paths: subject.paths(),
        };
        let effects = effect_set_to_record(tool.descriptor().effects());
        Ok(policy.evaluate_call(self.spec.mode, call.tool_name.as_str(), effects, &args))
    }

    /// Requests and awaits an approval; `Some` is the refusal the model reads instead.
    async fn approve(
        &mut self,
        round: u32,
        call: &ModelCall,
        effects: agent::EffectSet,
    ) -> Result<Option<(ToolStatus, String)>, Halt> {
        let approval = ApprovalId::random().map_err(|source| {
            Halt::from_error(
                turn_engine_err!(Entropy, "no approval id", source),
                &self.cancel,
            )
        })?;
        self.commit(TurnFact::ApprovalRequested {
            approval,
            tool_call: call.tool_call,
            tool_name: call.tool_name.clone(),
            effects: effect_set_to_record(effects),
            args: call.args.clone(),
        })
        .await?;
        self.phase(round, TurnPhase::AwaitingApproval);
        Ok(match self.wait_for_approval(approval).await? {
            ApprovalVerdict::Approved => None,
            ApprovalVerdict::Denied { reason } => Some((
                ToolStatus::Denied,
                reason.map_or_else(
                    || "the user denied this call".to_owned(),
                    |reason| format!("the user denied this call: {reason}"),
                ),
            )),
            ApprovalVerdict::TimedOut => Some((
                ToolStatus::ApprovalTimedOut,
                "approval timed out; treat the call as denied".to_owned(),
            )),
            ApprovalVerdict::CancelledByStop => return Err(Halt::Stop),
        })
    }

    /// Waits without the budget running; only the token ends the wait early.
    async fn wait_for_approval(&mut self, approval: ApprovalId) -> Result<ApprovalVerdict, Halt> {
        let started = Instant::now();
        let verdict = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Err(Halt::Stop),
            verdict = self.ports.port.await_approval(approval) => verdict,
        };
        let waited = started.elapsed();
        self.paused += waited;
        self.budget_deadline += waited;
        verdict.map_err(|error| Halt::from_error(error, &self.cancel))
    }

    /// Commits `ToolCallStarted`; `Some` is the refusal for a resource wait that expired.
    async fn start(
        &self,
        tool_call: ToolCallId,
        deadline: Duration,
    ) -> Result<Option<(ToolStatus, &'static str)>, Halt> {
        let attempt = AttemptId::random().map_err(|source| {
            Halt::from_error(
                turn_engine_err!(Entropy, "no attempt id", source),
                &self.cancel,
            )
        })?;
        let started = self
            .race(self.ports.port.commit(TurnFact::ToolCallStarted {
                tool_call,
                attempt,
                deadline,
            }))
            .await?;
        match started {
            Ok(()) => Ok(None),
            Err(error) => match error.kind() {
                ErrorKind::WorkspaceBusy => Ok(Some((
                    ToolStatus::WorkspaceBusy,
                    "the workspace stayed busy",
                ))),
                ErrorKind::ResourceBusy => {
                    Ok(Some((ToolStatus::ResourceBusy, "a resource stayed busy")))
                }
                _ => Err(Halt::from_error(error, &self.cancel)),
            },
        }
    }

    /// Ends a call that never ran; the model reads the text and the turn continues.
    async fn refuse(
        &mut self,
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
            partial_effects: Effects::None,
        })
        .await?;
        self.open_tool = None;
        Ok(())
    }
}

/// `Possible` when a tool that can change the world ended before finishing.
fn partial_effects(effects: agent::EffectSet, status: &agent::ToolStatus) -> Effects {
    let early = matches!(
        status,
        agent::ToolStatus::TimedOut | agent::ToolStatus::Cancelled
    );
    if early && changes_world(effects) {
        Effects::Possible
    } else {
        Effects::None
    }
}

fn changes_world(effects: agent::EffectSet) -> bool {
    effects.iter().any(|effect| effect != Effect::ReadWorkspace)
}
