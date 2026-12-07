//! Stop: prompt return within the drain deadline, with partial text.

use std::{sync::Arc, time::Duration};

use agent::re_exports::CancellationToken;
use hn_code_turn_engine::{Outcome, TurnConfig, TurnFact};
use session::re_exports::{Mode, ToolStatus};
use tokio::time::{Instant, sleep};

use crate::fixtures::*;

async fn stop_after(cancel: &CancellationToken, after: Duration) {
    sleep(after).await;
    cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn stop_mid_stream_returns_stopped_with_partial_text_at_once() {
    let provider = FakeProvider::new(vec![vec![
        start(0),
        delta(0, "partial "),
        delta(0, "text"),
        Step::Hang,
    ]]);
    let port = FakePort::new("hi");
    let cancel = CancellationToken::new();
    let started = Instant::now();
    let (report, ()) = tokio::join!(
        run(
            &provider,
            Vec::new(),
            &port,
            spec(Mode::Agent, TurnConfig::default()),
            cancel.clone()
        ),
        stop_after(&cancel, Duration::from_secs(2)),
    );
    assert_eq!(started.elapsed(), Duration::from_secs(2));
    let Outcome::Stopped {
        partial,
        drain_timed_out,
    } = report.outcome
    else {
        panic!("expected stopped, got {:?}", report.outcome);
    };
    assert!(!drain_timed_out);
    assert_eq!(partial.len(), 1);
    assert_eq!(partial[0].text, "partial text");
    assert!(
        !port
            .facts()
            .iter()
            .any(|f| matches!(f, TurnFact::RoundCompleted { .. }))
    );
}

#[tokio::test(start_paused = true)]
async fn stop_before_any_text_reports_no_partial_block() {
    let provider = FakeProvider::new(vec![vec![start(0), Step::Hang]]);
    let port = FakePort::new("hi");
    let cancel = CancellationToken::new();
    let (report, ()) = tokio::join!(
        run(
            &provider,
            Vec::new(),
            &port,
            spec(Mode::Agent, TurnConfig::default()),
            cancel.clone()
        ),
        stop_after(&cancel, Duration::from_secs(1)),
    );
    assert!(matches!(report.outcome, Outcome::Stopped { ref partial, .. } if partial.is_empty()));
}

#[tokio::test(start_paused = true)]
async fn stop_before_the_first_round_makes_no_provider_call() {
    let provider = FakeProvider::new(vec![text_round("x")]);
    let port = FakePort::new("hi");
    let cancel = CancellationToken::new();
    cancel.cancel();
    let report = run(
        &provider,
        Vec::new(),
        &port,
        spec(Mode::Agent, TurnConfig::default()),
        cancel,
    )
    .await;
    assert!(matches!(report.outcome, Outcome::Stopped { .. }));
    assert!(provider.requests().is_empty());
    assert_eq!(report.rounds, 0);
}

#[tokio::test(start_paused = true)]
async fn stop_during_a_cooperative_tool_records_its_cancelled_outcome() {
    let tool = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(600),
        Behavior::HonourCancel,
    ));
    let provider = FakeProvider::new(vec![tool_round("c1", "read")]);
    let port = FakePort::new("hi");
    let cancel = CancellationToken::new();
    let started = Instant::now();
    let (report, ()) = tokio::join!(
        run(
            &provider,
            vec![tool],
            &port,
            spec(Mode::Agent, TurnConfig::default()),
            cancel.clone()
        ),
        stop_after(&cancel, Duration::from_secs(3)),
    );
    assert_eq!(started.elapsed(), Duration::from_secs(3));
    assert!(matches!(
        report.outcome,
        Outcome::Stopped {
            drain_timed_out: false,
            ..
        }
    ));
    let cancelled = port.facts().iter().any(|f| {
        matches!(
            f,
            TurnFact::ToolCallCompleted {
                status: ToolStatus::Cancelled,
                ..
            }
        )
    });
    assert!(cancelled);
}

#[tokio::test(start_paused = true)]
async fn stop_during_a_hung_tool_returns_within_the_drain_deadline() {
    let tool = Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(600),
        Behavior::Hang,
    ));
    let provider = FakeProvider::new(vec![tool_round("c1", "read")]);
    let port = FakePort::new("hi");
    let cancel = CancellationToken::new();
    let started = Instant::now();
    let (report, ()) = tokio::join!(
        run(
            &provider,
            vec![tool],
            &port,
            spec(Mode::Agent, TurnConfig::default()),
            cancel.clone()
        ),
        stop_after(&cancel, Duration::from_secs(1)),
    );
    assert_eq!(started.elapsed(), Duration::from_secs(1 + 10));
    assert!(matches!(
        report.outcome,
        Outcome::Stopped {
            drain_timed_out: true,
            ..
        }
    ));
    // The actor closes the dropped call; the engine reports it open instead.
    assert!(
        !port
            .facts()
            .iter()
            .any(|f| matches!(f, TurnFact::ToolCallCompleted { .. }))
    );
    let open = report.open_tool.expect("the dropped call is reported open");
    assert_eq!(open.partial_effects, session::re_exports::Effects::None);
}
