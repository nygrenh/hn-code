//! The command environment a call is decided, approved and started with.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use agent::{
    EffectSet,
    re_exports::{CommandEnvironment, EnvironmentIdentity},
};
use exec::{Environment, KeptEnvironment, SourceIdentity};
use hn_code_turn_engine::{ApprovalVerdict, EnvironmentAnswer, Outcome, TurnFact};
use session::{
    ToolDecision,
    re_exports::{Effect, Mode, ToolStatus},
};

use crate::{
    children::log_provider,
    fixtures::*,
    stubs::{Matcher, policy_with},
    tools::last_tool_result,
};

#[derive(Debug)]
struct Kept(u8);

impl KeptEnvironment for Kept {
    fn identity(&self) -> EnvironmentIdentity {
        EnvironmentIdentity::from_bytes([self.0; 32])
    }
    fn source(&self) -> SourceIdentity {
        SourceIdentity::from_bytes([self.0; 32])
    }
    fn commit(&self) -> &str {
        "commit"
    }
    fn system(&self) -> &str {
        "system"
    }
    fn variables(&self) -> Vec<String> {
        Vec::new()
    }
    fn environment(&self) -> Result<Environment, exec::Error> {
        Environment::standard().set("MARK", self.0.to_string())
    }
}

fn captured(active: &Arc<AtomicBool>) -> EnvironmentAnswer {
    let active = Arc::clone(active);
    let check = Arc::new(move || active.load(Ordering::SeqCst));
    EnvironmentAnswer::Ready(
        CommandEnvironment::captured(Arc::new(Kept(7)), check).expect("usable"),
    )
}

fn command() -> Arc<FakeTool> {
    let effects = EffectSet::from_iter([agent::Effect::RunProcess, agent::Effect::WriteWorkspace]);
    let bound = Duration::from_secs(60);
    Arc::new(FakeTool::new(
        "run_command",
        effects,
        bound,
        Behavior::Reply("ran"),
    ))
}

fn provider() -> FakeProvider {
    FakeProvider::new(vec![tool_round("c1", "run_command"), text_round("done")])
}

/// Decision and identity of every child request.
fn requested(port: &FakePort) -> Vec<(ToolDecision, Option<EnvironmentIdentity>)> {
    port.facts()
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::ToolCallRequested {
                origin: event_records::ToolOrigin::Script { .. },
                decision,
                environment,
                ..
            } => Some((*decision, *environment)),
            _ => None,
        })
        .collect()
}

fn any_rule() -> session::Policy {
    let rule = ("run_command", Effect::RunProcess, Matcher::Any);
    policy_with(Mode::Agent, &[rule])
}

#[tokio::test(start_paused = true)]
async fn a_refused_environment_stops_the_call_before_it_is_requested() {
    let (provider, tool) = (log_provider(&[("run_command", "{}")]), command());
    let port = FakePort::with_policy("hi", any_rule());
    port.edit(|state| {
        let text = "flake.nix changed since the capture";
        state.environment = Some(EnvironmentAnswer::Refused(text.to_owned()));
    });
    let report = run_default(&provider, vec![tool.clone()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(requested(&port), []);
    assert_eq!(tool.invocations(), 0);
    let result = last_tool_result(&provider);
    assert!(
        result.contains("flake.nix changed since the capture"),
        "{result}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_baseline_any_rule_does_not_allow_a_call_in_a_captured_environment() {
    let port = FakePort::with_policy("hi", any_rule());
    run_default(&provider(), vec![command()], &port).await;
    assert!(matches!(
        requested(&port).as_slice(),
        [(ToolDecision::RuleAllowed(_), None)]
    ));

    let port = FakePort::with_policy("hi", any_rule());
    let active = Arc::new(AtomicBool::new(true));
    port.edit(|state| {
        state.environment = Some(captured(&active));
        state.approval = Some((Duration::ZERO, ApprovalVerdict::Approved));
    });
    let tool = command();
    run_default(&provider(), vec![tool.clone()], &port).await;
    let identity = Some(EnvironmentIdentity::from_bytes([7; 32]));
    assert_eq!(requested(&port), [(ToolDecision::NeedsApproval, identity)]);
    assert_eq!(tool.invocations(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_change_during_the_approval_wait_never_starts_the_call() {
    let (provider, tool) = (provider(), command());
    let port = Arc::new(FakePort::new("hi"));
    let active = Arc::new(AtomicBool::new(true));
    port.edit(|state| {
        state.environment = Some(captured(&active));
        state.approval = Some((Duration::from_secs(10), ApprovalVerdict::Approved));
    });
    let change = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        active.store(false, Ordering::SeqCst);
    };
    let (report, ()) = tokio::join!(run_default(&provider, vec![tool.clone()], &port), change);
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(tool.invocations(), 0);
    let native_start = port.facts().iter().any(|fact| {
        matches!(
            fact,
            TurnFact::ToolCallStarted {
                deadline_class: event_records::ToolDeadline::Native,
                ..
            }
        )
    });
    assert!(!native_start);
    assert!(port.facts().iter().any(|fact| matches!(
        fact,
        TurnFact::ToolCallCompleted {
            status: ToolStatus::EnvironmentChanged,
            duration: None,
            partial_effects: session::re_exports::Effects::None,
            ..
        }
    )));
}

#[tokio::test(start_paused = true)]
async fn a_tool_that_runs_no_process_never_asks_for_an_environment() {
    let provider = FakeProvider::new(vec![tool_round("c1", "edit"), text_round("done")]);
    let port = FakePort::new("hi");
    let bound = Duration::from_secs(60);
    let tool = FakeTool::new("edit", write_effects(), bound, Behavior::Reply("ok"));
    port.edit(|state| state.approval = Some((Duration::ZERO, ApprovalVerdict::Approved)));
    run_default(&provider, vec![Arc::new(tool)], &port).await;
    assert_eq!(requested(&port), [(ToolDecision::NeedsApproval, None)]);
    port.edit(|state| assert_eq!(state.environments_asked, 0));
}
