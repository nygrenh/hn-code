//! Each S3-1 §2.8 deadline fires with its outcome.

use std::{sync::Arc, time::Duration};

use agent::{ModelEvent, ServedModel, re_exports::CancellationToken};
use hn_code_turn_engine::{
    ApprovalVerdict, Outcome, TurnConfig, TurnConfigParts, TurnDelta, TurnFact, TurnPhase,
    TurnReport,
};
use session::re_exports::{FailureClass, Mode, ModelCallStatus, ToolStatus};
use tokio::time::Instant;

use crate::fixtures::*;

pub fn class(report: &TurnReport) -> FailureClass {
    match &report.outcome {
        Outcome::Failed { failure, .. } => failure.class,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn round_status(port: &FakePort) -> Vec<ModelCallStatus> {
    port.facts()
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::RoundCompleted { status, .. } => Some(*status),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn defaults_match_the_deadline_table() {
    let parts = *TurnConfig::default().parts();
    assert_eq!(parts.provider_idle, Duration::from_secs(120));
    assert_eq!(parts.provider_call_max, Duration::from_secs(15 * 60));
    assert_eq!(parts.turn_active_budget, Duration::from_secs(60 * 60));
    assert_eq!(parts.resource_wait_max, Duration::from_secs(10 * 60));
    assert_eq!(parts.stop_drain_deadline, Duration::from_secs(10));
    assert_eq!(parts.tool_kill_grace, Duration::from_secs(3));
    assert_eq!(parts.store_op_deadline, Duration::from_secs(10));
}

#[test]
fn zero_deadline_or_block_bound_is_rejected_by_field() {
    for (field, change) in [
        (
            "provider_idle",
            (|p: &mut TurnConfigParts| p.provider_idle = Duration::ZERO)
                as fn(&mut TurnConfigParts),
        ),
        ("max_block_bytes", |p| p.max_block_bytes = 1),
        ("max_pending_intent_bytes", |p| {
            p.max_pending_intent_bytes = 1024
        }),
        ("max_result_bytes_in_flight", |p| {
            p.max_result_bytes_in_flight = usize::MAX
        }),
        ("turn_active_budget", |p| {
            p.turn_active_budget = Duration::ZERO
        }),
    ] {
        let mut parts = TurnConfigParts::default();
        change(&mut parts);
        let error = TurnConfig::try_new(parts).expect_err("invalid config");
        assert_eq!(
            error.kind(),
            hn_code_turn_engine::ErrorKind::InvalidConfig { field }
        );
    }
}

#[tokio::test(start_paused = true)]
async fn provider_first_event_expiry_fails_provider_timeout() {
    let provider = FakeProvider::new(vec![vec![Step::Hang]]);
    let port = FakePort::new("hi");
    let started = Instant::now();
    let report = run_default(&provider, Vec::new(), &port).await;
    assert_eq!(class(&report), FailureClass::ProviderTimeout);
    assert_eq!(started.elapsed(), FIRST_EVENT_MAX);
    assert_eq!(round_status(&port), [ModelCallStatus::TimedOut]);
}

#[tokio::test(start_paused = true)]
async fn a_slow_first_event_does_not_use_up_the_call() {
    let provider = FakeProvider::new(vec![vec![
        Step::Sleep(Duration::from_secs(50)),
        start(0),
        Step::Sleep(Duration::from_secs(20)),
        delta(0, "x"),
        Step::Sleep(Duration::from_secs(20)),
        delta(0, "x"),
    ]]);
    let port = FakePort::new("hi");
    let config = config(|p| p.provider_call_max = Duration::from_secs(30));
    let started = Instant::now();
    let report = run(
        &provider,
        Vec::new(),
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert_eq!(class(&report), FailureClass::ProviderTimeout);
    assert_eq!(started.elapsed(), Duration::from_secs(80));
}

#[tokio::test(start_paused = true)]
async fn the_queue_for_the_model_counts_against_nothing() {
    let provider = FakeProvider::new(vec![text_round("done")]);
    let port = FakePort::new("hi");
    let wait = Duration::from_secs(24 * 60 * 60);
    port.edit(|state| state.model_wait = wait);
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    assert_eq!(report.wall, wait);
    assert_eq!(report.active, Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_stop_ends_the_queue_for_the_model_at_once() {
    let provider = FakeProvider::new(vec![text_round("done")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.model_wait = Duration::MAX);
    let cancel = CancellationToken::new();
    let spec = spec(Mode::Agent, TurnConfig::default());
    let turn = run(&provider, Vec::new(), &port, spec, cancel.clone());
    let started = Instant::now();
    let stop = async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        cancel.cancel();
    };
    let (report, ()) = tokio::join!(turn, stop);
    assert!(matches!(report.outcome, Outcome::Stopped { .. }));
    assert_eq!(started.elapsed(), Duration::from_secs(3));
    assert!(port.facts().is_empty());
    assert!(provider.requests().is_empty());
}

#[tokio::test(start_paused = true)]
async fn provider_metadata_refreshes_the_deadline_without_showing_generation() {
    let provider = FakeProvider::new(vec![vec![
        Step::Event(ModelEvent::Served {
            model: ServedModel::try_new("local-model").expect("served model"),
            provider: None,
        }),
        start(0),
        Step::Hang,
    ]]);
    let port = FakePort::new("hi");
    let started = Instant::now();
    let report = run_default(&provider, Vec::new(), &port).await;
    assert_eq!(class(&report), FailureClass::ProviderTimeout);
    assert_eq!(started.elapsed(), Duration::from_secs(120));
    let phases: Vec<_> = port
        .deltas()
        .into_iter()
        .filter_map(|delta| match delta {
            TurnDelta::Phase { phase, .. } => Some(phase),
            _ => None,
        })
        .collect();
    assert_eq!(phases, [TurnPhase::WaitingForModel]);
}

#[tokio::test(start_paused = true)]
async fn provider_idle_expiry_fails_provider_timeout_and_keeps_partial_text() {
    let provider = FakeProvider::new(vec![vec![start(0), delta(0, "half"), Step::Hang]]);
    let port = FakePort::new("hi");
    let started = Instant::now();
    let report = run_default(&provider, Vec::new(), &port).await;
    assert_eq!(class(&report), FailureClass::ProviderTimeout);
    assert_eq!(started.elapsed(), Duration::from_secs(120));
    let Outcome::Failed { partial, .. } = &report.outcome else {
        unreachable!()
    };
    assert_eq!(partial.len(), 1);
    assert_eq!(partial[0].text, "half");
}

#[tokio::test(start_paused = true)]
async fn provider_call_max_expiry_fails_even_while_events_keep_arriving() {
    let mut steps = vec![start(0)];
    for _ in 0..100 {
        steps.push(Step::Sleep(Duration::from_secs(5)));
        steps.push(delta(0, "x"));
    }
    let provider = FakeProvider::new(vec![steps]);
    let port = FakePort::new("hi");
    let config = config(|p| p.provider_call_max = Duration::from_secs(30));
    let started = Instant::now();
    let report = run(
        &provider,
        Vec::new(),
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert_eq!(class(&report), FailureClass::ProviderTimeout);
    assert_eq!(started.elapsed(), Duration::from_secs(30));
}

#[tokio::test(start_paused = true)]
async fn turn_active_budget_expiry_mid_stream_fails_turn_budget_exceeded() {
    let mut steps = vec![start(0)];
    for _ in 0..100 {
        steps.push(Step::Sleep(Duration::from_secs(5)));
        steps.push(delta(0, "x"));
    }
    let provider = FakeProvider::new(vec![steps]);
    let port = FakePort::new("hi");
    let config = config(|p| p.turn_active_budget = Duration::from_secs(22));
    let started = Instant::now();
    let report = run(
        &provider,
        Vec::new(),
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert_eq!(class(&report), FailureClass::TurnBudgetExceeded);
    assert_eq!(started.elapsed(), Duration::from_secs(22));
    // The actor's completion closes the open call; the engine does not.
    assert!(round_status(&port).is_empty());
}

#[tokio::test(start_paused = true)]
async fn turn_active_budget_expiry_during_a_tool_cancels_it_and_fails() {
    let tool = FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(600),
        Behavior::HonourCancel,
    );
    let provider = FakeProvider::new(vec![tool_round("c1", "read")]);
    let port = FakePort::new("hi");
    let config = config(|p| p.turn_active_budget = Duration::from_secs(30));
    let report = run(
        &provider,
        vec![Arc::new(tool)],
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert_eq!(class(&report), FailureClass::TurnBudgetExceeded);
    let cancelled = port.facts().iter().any(|fact| {
        matches!(
            fact,
            TurnFact::ToolCallCompleted {
                status: ToolStatus::Cancelled,
                ..
            }
        )
    });
    assert!(cancelled, "the drained tool's own outcome is recorded");
}

#[tokio::test(start_paused = true)]
async fn tool_deadline_expiry_times_out_the_call_and_the_turn_continues() {
    let tool = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(5),
        Behavior::Hang,
    ));
    let provider = FakeProvider::new(vec![tool_round("c1", "read"), text_round("done")]);
    let port = FakePort::new("hi");
    let started = Instant::now();
    let report = run_default(&provider, vec![tool], &port).await;
    assert!(matches!(report.outcome, Outcome::Failed { .. }));
    assert!(report.drain_timed_out);
    assert_eq!(started.elapsed(), Duration::from_secs(5 + 3 + 10));
    assert_eq!(provider.requests().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn approval_wait_is_excluded_from_the_active_budget() {
    let tool = Arc::new(FakeTool::new(
        "write",
        write_effects(),
        Duration::from_secs(5),
        Behavior::Reply("ok"),
    ));
    let provider = FakeProvider::new(vec![tool_round("c1", "write"), text_round("done")]);
    let port = FakePort::new("hi");
    port.edit(|state| state.approval = Some((Duration::from_secs(100), ApprovalVerdict::Approved)));
    let config = config(|p| p.turn_active_budget = Duration::from_secs(50));
    let report = run(
        &provider,
        vec![tool],
        &port,
        spec(Mode::Agent, config),
        CancellationToken::new(),
    )
    .await;
    assert!(
        matches!(report.outcome, Outcome::Completed { .. }),
        "{report:?}"
    );
    assert_eq!(report.wall, Duration::from_secs(100));
    assert_eq!(report.active, Duration::ZERO);
}
