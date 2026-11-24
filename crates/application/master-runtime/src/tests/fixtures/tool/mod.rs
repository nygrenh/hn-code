//! A `run_command` tool that needs approval in `ask` mode, and a round that calls it.
use crate::prelude::*;

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use agent::{
    Effect, EffectSet, FinishReason, ModelEvent, OutputKind, ProviderCallId, Tool, ToolArgs,
    ToolContext, ToolDeadlines, ToolDescriptor, ToolName, ToolOutcome, ToolStatus,
    re_exports::BoxFuture,
};

use super::Step;

/// Declares `RunProcess`, so `ask` mode waits for an approval before it runs.
#[derive(Debug)]
pub(crate) struct ProcessTool {
    descriptor: ToolDescriptor,
    pub(crate) invoked: AtomicUsize,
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
        Box::pin(async { Ok(ToolOutcome::new(ToolStatus::Ok, "ran")) })
    }
}

/// A round that calls `run_command` once.
pub(crate) fn tool_round(id: &str) -> Vec<Step> {
    let call_id = ProviderCallId::try_new(id).expect("call id");
    vec![
        Step::Event(ModelEvent::ToolCallStart {
            call_id: call_id.clone(),
            name: ToolName::try_new("run_command").expect("name"),
        }),
        Step::Event(ModelEvent::ToolArgsDelta {
            call_id: call_id.clone(),
            json: String::from("{\"command\":\"make test\"}"),
        }),
        Step::Event(ModelEvent::ToolCallEnd { call_id }),
        Step::Event(ModelEvent::Finish {
            reason: FinishReason::ToolUse,
        }),
    ]
}
