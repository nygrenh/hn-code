//! Concurrent script children through the actor: order, cut-offs, fences, crashes, load.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::{Effect, EffectSet, Tool};
use session::{
    SessionEvent, ToolCallCompleted, ToolCallRequested,
    re_exports::{ToolCallId, ToolStatus},
};
use work_queue::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, Effect as RuleEffect, ItemPayload,
    PolicyRuleChange, ProfileChoice, SetPolicy, TimeoutChoice, TurnPayload,
};

use super::{
    branches::{try_submit, turn_lane},
    fixtures::{Act, FakeTool, Harness},
};
use crate::SessionHandle;

mod barriers;
mod budget;
mod capture;
mod crash;
mod cutoff;
mod load;
mod order;
mod physical;
mod reads;

pub(super) fn tool(name: &str, effect: Effect, act: Act) -> Arc<dyn Tool> {
    Arc::new(FakeTool::new(name, EffectSet::from(effect), act))
}

/// `count` calls of `name` with distinct arguments.
fn calls(name: &str, count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|index| serde_json::json!([name, format!("{{\"n\":{index}}}")]))
        .collect()
}

/// Lets every tool write without an approval.
async fn allow_writes(harness: &Harness, handle: &SessionHandle) {
    let rule = AllowRuleSpec {
        tool: AllowRuleTool::new("*").expect("tool"),
        effect: RuleEffect::WriteWorkspace,
        matcher: AllowMatcher::Any,
        environment: None,
    };
    let policy = SetPolicy::new(
        None,
        ProfileChoice::Keep,
        TimeoutChoice::Keep,
        vec![PolicyRuleChange::Add(rule)],
    )
    .expect("policy");
    let item = try_submit(handle, turn_lane(TurnPayload::SetPolicy(policy)))
        .await
        .expect("policy enqueued");
    harness
        .wait_item(item, work_queue::ItemState::is_terminal)
        .await;
}

fn completions(events: &[SessionEvent]) -> Vec<&ToolCallCompleted> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolCallCompleted(completed) => Some(&**completed),
            _ => None,
        })
        .collect()
}

fn parents(events: &[SessionEvent]) -> Vec<&ToolCallCompleted> {
    let mut completed = completions(events);
    completed.retain(|completed| completed.child_digest.is_some());
    completed
}

fn children(events: &[SessionEvent]) -> Vec<&ToolCallCompleted> {
    let mut completed = completions(events);
    completed.retain(|completed| completed.child_digest.is_none());
    completed
}

/// Requested children in admission order.
fn requested(events: &[SessionEvent]) -> Vec<&ToolCallRequested> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolCallRequested(request) if request.origin.parent().is_some() => {
                Some(&**request)
            }
            _ => None,
        })
        .collect()
}

fn started_at(events: &[SessionEvent], call: ToolCallId) -> usize {
    events
        .iter()
        .position(|event| {
            matches!(event, SessionEvent::ToolCallStarted(started) if started.tool_call_id == call)
        })
        .expect("started")
}

fn completed_at(events: &[SessionEvent], call: ToolCallId) -> usize {
    events
        .iter()
        .position(|event| {
            matches!(event, SessionEvent::ToolCallCompleted(end) if end.tool_call_id == call)
        })
        .expect("completed")
}
