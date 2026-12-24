//! The environment of a command, from its request to its launch.
use crate::prelude::*;

use std::sync::{Arc, atomic::Ordering};

use agent::{Effect, EffectSet};
use exec::{Environment, KeptEnvironment};
use session::{
    ApprovalDecision, SessionEvent, ToolCallCompleted, ToolDecision,
    re_exports::{
        AllowMatcher, AllowRuleSpec, AllowRuleTool, Effects, EnvironmentIdentity, ToolStatus,
    },
};
use tokio::{sync::Semaphore, time::timeout};

use super::{
    approval::{approve, pending_approval},
    fixtures::{
        Act, FakeTool, Harness, Kept, WAIT, config, device, enqueue, events, finished, text_round,
        tool_round, wait_events,
    },
};
use crate::{RespondApprovalRequest, SessionHandle};

const OLD: u8 = 7;
const NEW: u8 = 8;

/// Two commands, one per round, then the end of the turn.
async fn running(calls: usize) -> Harness {
    let mut scripts: Vec<_> = (0..calls)
        .map(|_| tool_round("c1", "run_command", "{}"))
        .collect();
    scripts.push(text_round("done"));
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let effects = EffectSet::from_iter([Effect::RunProcess, Effect::WriteWorkspace]);
    let tool = FakeTool::new("run_command", effects, Act::Execute);
    harness.with_tools(vec![Arc::new(tool)]);
    harness
}

fn identity(byte: u8) -> Option<EnvironmentIdentity> {
    Some(EnvironmentIdentity::from_bytes([byte; 32]))
}

async fn turn_end(handle: &SessionHandle) -> Vec<SessionEvent> {
    wait_events(handle, |events| !finished(events).is_empty()).await
}

fn starts(events: &[SessionEvent]) -> Vec<Option<EnvironmentIdentity>> {
    let native = |event: &SessionEvent| match event {
        SessionEvent::ToolCallStarted(started)
            if started.deadline_class == event_records::ToolDeadline::Native =>
        {
            Some(started.environment)
        }
        _ => None,
    };
    events.iter().filter_map(native).collect()
}

/// The ends of the commands, without their scripts.
fn ends(events: &[SessionEvent]) -> Vec<&ToolCallCompleted> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolCallCompleted(done) if done.child_digest.is_none() => {
                Some(done.as_ref())
            }
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_activation_during_the_approval_wait_never_starts_the_command() {
    let mut harness = running(1).await;
    let kept = Arc::new(Kept(OLD));
    harness.environment.activate(Some(Arc::clone(&kept)));
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "go").await;
    let approval = pending_approval(&handle).await;
    harness.environment.activate(Some(Arc::new(Kept(NEW))));
    assert!(Arc::strong_count(&kept) > 1, "the waiting call holds it");
    timeout(WAIT, handle.respond_approval(approve(approval, device())))
        .await
        .expect("in time")
        .expect("answer");
    let events = turn_end(&handle).await;
    assert_eq!(starts(&events), []);
    let ends = ends(&events);
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0].status, ToolStatus::EnvironmentChanged);
    assert_eq!(ends[0].environment, identity(OLD));
    assert_eq!(ends[0].partial_effects, Effects::None);
    assert_eq!(harness.executor.calls.load(Ordering::SeqCst), 0);
    assert_eq!(Arc::strong_count(&kept), 1, "nothing holds it any more");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_activation_between_the_start_and_the_launch_runs_nothing() {
    let mut harness = running(1).await;
    harness.environment.activate(Some(Arc::new(Kept(OLD))));
    let slot = Arc::new(Semaphore::new(0));
    *harness.executor.slot.lock().expect("lock") = Some(Arc::clone(&slot));
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "go").await;
    let approval = pending_approval(&handle).await;
    timeout(WAIT, handle.respond_approval(approve(approval, device())))
        .await
        .expect("in time")
        .expect("answer");
    wait_events(&handle, |events| !starts(events).is_empty()).await;
    harness.environment.activate(None);
    slot.add_permits(1);
    let events = turn_end(&handle).await;
    assert_eq!(starts(&events), [identity(OLD)]);
    assert_eq!(ends(&events)[0].status, ToolStatus::Error);
    assert_eq!(harness.executor.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remembered_rule_allows_only_its_own_environment() {
    let mut harness = running(3).await;
    harness.environment.activate(Some(Arc::new(Kept(OLD))));
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "go").await;
    let approval = pending_approval(&handle).await;
    let slot = Arc::new(Semaphore::new(0));
    *harness.executor.slot.lock().expect("lock") = Some(Arc::clone(&slot));
    let remember = AllowRuleSpec {
        tool: AllowRuleTool::new("run_command").expect("tool"),
        effect: work_queue::Effect::RunProcess,
        matcher: AllowMatcher::Any,
        environment: identity(OLD),
    };
    let answer = RespondApprovalRequest {
        decision: ApprovalDecision::Approve {
            remember: Some(remember),
        },
        ..approve(approval, device())
    };
    timeout(WAIT, handle.respond_approval(answer))
        .await
        .expect("in time")
        .expect("answer");
    // The second command waits for its slot, so the switch falls between two requests.
    slot.add_permits(1);
    wait_events(&handle, |events| starts(events).len() == 2).await;
    harness.environment.activate(None);
    slot.add_permits(1);
    let all = wait_events(&handle, |events| {
        let asked = |event: &&SessionEvent| matches!(event, SessionEvent::ApprovalRequested(_));
        events.iter().filter(asked).count() == 2
    })
    .await;
    let decisions: Vec<_> = all
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ToolCallRequested(call) if call.tool_name.as_str() == "run_command" => {
                Some((
                    matches!(call.decision, ToolDecision::RuleAllowed(_)),
                    call.environment,
                ))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        decisions,
        [(false, identity(OLD)), (true, identity(OLD)), (false, None)]
    );
    let ran = harness.executor.environment.lock().expect("lock").clone();
    let kept = Kept(OLD).environment().expect("usable");
    let scratch = harness.scratch();
    let kept = kept.set("HN_CODE_SCRATCH", scratch).expect("usable");
    assert_eq!(ran, Some(kept));
    assert_ne!(ran, Some(Environment::standard()));
    drop(events(&handle).await);
}
