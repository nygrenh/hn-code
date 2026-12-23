//! run_command through the local executor: status, output, timeout and cancel.
use std::time::{Duration, Instant};

use agent::ToolStatus;
use runtime_base::CancellationToken;

use crate::fixtures::{Fixture, error_message};

#[tokio::test]
async fn run_command_runs_in_the_folder_and_streams_output() {
    let fixture = Fixture::new();
    fixture.write("marker", "");
    let outcome = fixture
        .call("run_command", r#"{"command":"ls && echo done >&2"}"#)
        .await;
    assert_eq!(outcome.status(), &ToolStatus::Ok);
    assert_eq!(outcome.exit_code(), Some(0));
    // The output is reported once, in the preview.
    assert_eq!(outcome.summary(), "exit code 0");
    // The two streams have separate pipes, so their relative order is not fixed.
    let mut lines: Vec<_> = outcome.output_preview().split_inclusive('\n').collect();
    lines.sort_unstable();
    assert_eq!(lines, ["done\n", "marker\n"]);
    assert!(outcome.output().is_none());
    assert!(!outcome.truncated());
    assert_eq!(
        *fixture.progress.chunks.lock().unwrap(),
        outcome.output_preview().as_bytes()
    );
}

#[tokio::test]
async fn run_command_nonzero_exit_is_an_error_outcome_with_its_code() {
    let fixture = Fixture::new();
    let outcome = fixture
        .call("run_command", r#"{"command":"echo nope; exit 3"}"#)
        .await;
    assert_eq!(error_message(&outcome), "command exited with code 3");
    assert_eq!(outcome.exit_code(), Some(3));
    assert!(outcome.output_preview().ends_with("nope\n"));
}

#[tokio::test]
async fn run_command_large_output_keeps_the_tail_and_references_the_spool() {
    let fixture = Fixture::new();
    let outcome = fixture
        .call("run_command", r#"{"command":"seq 1 5000"}"#)
        .await;
    assert_eq!(outcome.status(), &ToolStatus::Ok);
    assert!(outcome.truncated());
    assert!(outcome.output_preview().ends_with("4999\n5000\n"));
    let blob = outcome.output().expect("spool blob");
    assert_eq!(
        blob.size(),
        fixture.spool.bytes.lock().unwrap().len() as u64
    );
    assert!(outcome.summary().contains("the full output is stored"));
}

#[tokio::test]
async fn run_command_timeout_argument_stops_the_command() {
    let fixture = Fixture::new();
    let started = Instant::now();
    let outcome = fixture
        .call("run_command", r#"{"command":"sleep 30","timeout":1}"#)
        .await;
    assert_eq!(outcome.status(), &ToolStatus::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn run_command_never_outlives_the_context_deadline() {
    let fixture = Fixture::new();
    let started = Instant::now();
    let outcome = fixture
        .call_with(
            "run_command",
            r#"{"command":"sleep 30","timeout":600}"#,
            CancellationToken::new(),
            Duration::from_millis(500),
        )
        .await;
    assert_eq!(outcome.status(), &ToolStatus::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn run_command_cancellation_stops_the_command() {
    let fixture = Fixture::new();
    let token = CancellationToken::new();
    let canceller = token.clone();
    let cancel = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        canceller.cancel();
    });
    let started = Instant::now();
    let outcome = fixture
        .call_with(
            "run_command",
            r#"{"command":"sleep 30"}"#,
            token,
            Duration::from_secs(60),
        )
        .await;
    cancel.await.expect("cancel task");
    assert_eq!(outcome.status(), &ToolStatus::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(10));
}
