//! A `run_command` tool that needs approval in `ask` mode, and a round that calls it.
use crate::prelude::*;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use agent::{
    Effect, EffectSet, FinishReason, ModelEvent, OperationGuard, OperationKind, OutputKind,
    ProviderCallId, Tool, ToolArgs, ToolContext, ToolDeadlines, ToolDescriptor, ToolName,
    ToolOutcome, ToolStatus, re_exports::BoxFuture,
};

use tokio::sync::Semaphore;

use super::Step;

/// Declares `RunProcess`, so `ask` mode waits for an approval before it runs.
#[derive(Debug)]
pub(crate) struct ProcessTool {
    descriptor: ToolDescriptor,
    pub(crate) invoked: AtomicUsize,
    /// Each call waits here for a permit.
    gate: Option<Arc<Semaphore>>,
}

impl ProcessTool {
    pub(crate) fn new() -> Self {
        Self {
            descriptor: ToolDescriptor::try_new(
                ToolName::try_new("run_command").expect("name"),
                "runs a command",
                "{\"type\":\"object\"}",
                EffectSet::from(Effect::RunProcess),
                ToolDeadlines::try_new(Duration::from_secs(30), Duration::from_secs(60))
                    .expect("deadlines"),
                OutputKind::Text,
            )
            .expect("descriptor"),
            invoked: AtomicUsize::new(0),
            gate: None,
        }
    }

    pub(crate) fn gated(gate: &Arc<Semaphore>) -> Self {
        Self {
            gate: Some(Arc::clone(gate)),
            ..Self::new()
        }
    }
}

impl Tool for ProcessTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn invoke<'a>(
        &'a self,
        _context: ToolContext<'a>,
        _args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        self.invoked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            if let Some(gate) = &self.gate {
                gate.acquire().await.expect("gate").forget();
            }
            Ok(ToolOutcome::new(ToolStatus::Ok, "ran"))
        })
    }
}

/// A `run_command` whose physical work outlives the call until the test ends it.
#[derive(Debug)]
pub(crate) struct LingeringTool {
    descriptor: ToolDescriptor,
    pub(crate) work: Mutex<Vec<OperationGuard>>,
}

impl LingeringTool {
    pub(crate) fn new() -> Self {
        Self {
            descriptor: ProcessTool::new().descriptor,
            work: Mutex::new(Vec::new()),
        }
    }
}

impl Tool for LingeringTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn invoke<'a>(
        &'a self,
        context: ToolContext<'a>,
        _args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        Box::pin(async move {
            let guard = context.begin_operation(OperationKind::Process, "lingering")?;
            self.work.lock().expect("work").push(guard);
            context.cancellation().cancelled().await;
            Ok(ToolOutcome::new(ToolStatus::Ok, "left behind"))
        })
    }
}

/// `x*40000` is that many `x`: a script's source is bounded below what it can build.
fn expanded(command: &str) -> String {
    match command
        .split_once('*')
        .and_then(|(text, count)| Some((text, count.parse().ok()?)))
    {
        Some((text, count)) => text.repeat(count),
        None => command.to_owned(),
    }
}

/// Fake delegated entry: each source line is one `run_command` child, all submitted at once.
#[derive(Debug)]
pub(crate) struct TestScript(ToolDescriptor);

impl TestScript {
    pub(crate) fn new() -> Self {
        Self(
            ToolDescriptor::try_new_delegated(
                ToolName::try_new("run_script").expect("name"),
                "runs a test script",
                r#"{"type":"object"}"#,
            )
            .expect("descriptor"),
        )
    }
}

impl agent::DelegatedTool for TestScript {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.0
    }
    fn invoke<'a>(
        &'a self,
        context: agent::ScriptContext<'a>,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        Box::pin(async move {
            let mut tickets = Vec::new();
            for (index, command) in context.source().as_str().lines().enumerate() {
                if let Some(title) = command.strip_prefix("plan:") {
                    let proposals = context.proposals().expect("a planning turn");
                    proposals.propose(title, "1. Do it.")?;
                    continue;
                }
                let command = expanded(command);
                let request = agent::SubCallRequest::new(
                    ToolName::try_new("run_command")?,
                    ToolArgs::try_new(format!("{{\"command\":\"{command}\"}}"))?,
                    None,
                    agent::CorrelationKey::new(u64::try_from(index).unwrap_or(u64::MAX)),
                );
                tickets.push(context.sub_calls().submit(request).await?);
            }
            let mut status = ToolStatus::Ok;
            context.work().rest();
            for ticket in tickets {
                let outcome = ticket.outcome().await;
                if outcome.status() != agent::SubCallStatus::Ok {
                    status = ToolStatus::Error {
                        message: outcome.diagnostic().to_owned(),
                    };
                }
            }
            context.work().resume().await?;
            Ok(ToolOutcome::new(status, "script ended"))
        })
    }
}

/// A round whose script runs `make test` once.
pub(crate) fn tool_round(id: &str) -> Vec<Step> {
    script_round(id, &["make test"])
}

/// A round whose script runs every command concurrently; `plan:` and a title proposes a plan.
pub(crate) fn script_round(id: &str, commands: &[&str]) -> Vec<Step> {
    let call_id = ProviderCallId::try_new(id).expect("call id");
    vec![
        Step::Event(ModelEvent::ToolCallStart {
            call_id: call_id.clone(),
            name: ToolName::try_new("run_script").expect("name"),
        }),
        Step::Event(ModelEvent::ToolArgsDelta {
            call_id: call_id.clone(),
            json: format!("{{\"code\":\"{}\"}}", commands.join("\\n")),
        }),
        Step::Event(ModelEvent::ToolCallEnd { call_id }),
        Step::Event(ModelEvent::Finish {
            reason: FinishReason::ToolUse,
        }),
    ]
}
