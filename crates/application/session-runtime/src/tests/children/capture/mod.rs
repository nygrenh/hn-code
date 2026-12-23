//! What a call's durable end says about its output, and what is still readable after a reopen.
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::{ChatMessage, Effect, EffectSet, ToolStatus as AgentStatus, re_exports::BoxFuture};
use blobs_fs::FsLimits;
use event_records::{CaptureLoss, CaptureState};
use serde_json::json;
use session::{SessionDb, ToolCallCompleted, re_exports::ToolStatus};
use tokio::{sync::Semaphore, time::timeout};
use work_queue::{ItemState, StopScope};

use super::super::{
    fixtures::{
        Act, Command, DRAIN, FakeTool, Fault, FsSpools, Harness, Rule, Step, Target, WAIT, config,
        enqueue, events, finished, script_round, text_round, wait_events,
    },
    steer::steer,
    stop::stop,
    turn::timeout_shutdown,
};
use super::{children, parents, requested, tool};
use crate::{SessionSpool, SessionSpools, SpoolKey};

fn command(status: AgentStatus, output: &[u8]) -> Command {
    Command {
        status,
        output: output.to_vec(),
        last_words: None,
        lost: false,
    }
}

fn failed() -> AgentStatus {
    AgentStatus::Error {
        message: "exit 3".to_owned(),
    }
}

async fn harness_with(act: Act, deadline: Duration) -> Harness {
    let scripts = vec![
        script_round("run", json!(["run", "{}"])),
        text_round("done"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let effects = EffectSet::from(Effect::ReadWorkspace);
    let tool = FakeTool::with_deadline("run", effects, act, deadline);
    harness.with_tools(vec![Arc::new(tool)]);
    harness
}

/// Runs the script's one call to its end.
async fn run(harness: &mut Harness) -> ToolCallCompleted {
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "run").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let end = children(&events(&handle).await)[0].clone();
    timeout_shutdown(&handle).await;
    end
}

/// Reopens the session, finds the same evidence and has a script read `bytes` through it.
async fn assert_reopened(harness: &mut Harness, end: &ToolCallCompleted, bytes: Option<&[u8]>) {
    let (handle, _exit) = harness.start().await;
    let row = harness.reader().await.tool_call(end.tool_call_id).await;
    let row = row.expect("read").expect("row");
    assert_eq!((&row.capture, &row.output), (&end.capture, &end.output));
    let id = end.tool_call_id.to_string();
    let step = if bytes.is_some() { "read" } else { "missing" };
    // Rounds the first turn never reached would play first.
    harness.provider.clear();
    harness
        .provider
        .push(script_round("read", json!({(step): id})));
    harness.provider.push(text_round("read"));
    let item = enqueue(&handle, "read").await;
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    let recorded = events(&handle).await;
    let printed = *parents(&recorded).last().expect("script");
    assert_eq!(printed.status, ToolStatus::Ok);
    if let Some(bytes) = bytes {
        assert_eq!(printed.output_preview.as_str().as_bytes(), bytes);
        let output = printed.output.as_ref().expect("printed");
        assert_eq!(output.digest, session::re_exports::BlobDigest::of(bytes));
    }
}

fn span(end: &ToolCallCompleted) -> (CaptureState, u64, u64, Option<u64>, Option<CaptureLoss>) {
    let capture = end.capture.as_ref().expect("capture");
    (
        capture.state,
        capture.retained_start,
        capture.retained_bytes,
        capture.total_bytes,
        capture.loss,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nonzero_command_keeps_its_whole_output() {
    let act = Act::Command(command(failed(), b"E1 failed"));
    let mut harness = harness_with(act, WAIT).await;
    let end = run(&mut harness).await;
    assert_eq!((end.status, end.exit_code), (ToolStatus::Error, Some(3)));
    assert_eq!(span(&end), (CaptureState::Complete, 0, 9, Some(9), None));
    assert_reopened(&mut harness, &end, Some(b"E1 failed")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_past_its_deadline_keeps_its_last_words() {
    let slow = Command {
        last_words: Some(b" last".to_vec()),
        ..command(AgentStatus::TimedOut, b"first")
    };
    let mut harness = harness_with(Act::Command(slow), Duration::from_millis(200)).await;
    let end = run(&mut harness).await;
    assert_eq!(end.status, ToolStatus::TimedOut);
    assert_eq!(span(&end), (CaptureState::Complete, 0, 10, Some(10), None));
    assert_reopened(&mut harness, &end, Some(b"first last")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_command_that_returned_no_output_keeps_its_spool() {
    let lost = Command {
        lost: true,
        ..command(failed(), b"unpublished")
    };
    let mut harness = harness_with(Act::Command(lost), WAIT).await;
    let end = run(&mut harness).await;
    let interrupted = Some(CaptureLoss::Interrupted);
    assert_eq!(
        span(&end),
        (CaptureState::Incomplete, 0, 11, None, interrupted)
    );
    assert_reopened(&mut harness, &end, Some(b"unpublished")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn output_past_the_cap_is_recorded_as_a_kept_prefix() {
    let act = Act::Command(command(failed(), b"kept, dropped"));
    let mut harness = harness_with(act, WAIT).await;
    harness.fs_limits = FsLimits::DEFAULT.with_max_spool_bytes(4);
    let end = run(&mut harness).await;
    let limit = Some(CaptureLoss::Limit);
    assert_eq!(span(&end), (CaptureState::Capped, 0, 4, None, limit));
    assert!(end.output_truncated);
    harness.fs_limits = FsLimits::DEFAULT;
    assert_reopened(&mut harness, &end, Some(b"kept")).await;
}

/// Spools that take output and then cannot publish it.
struct Unpublishable(FsSpools);

struct UnpublishableSpool(Arc<dyn SessionSpool>, bool);

impl SessionSpools for Unpublishable {
    fn open(&self, key: SpoolKey) -> BoxFuture<'_, Result<Arc<dyn SessionSpool>, Error>> {
        Box::pin(async move {
            let spool = self.0.open(key).await?;
            Ok(Arc::new(UnpublishableSpool(spool, true)) as Arc<dyn SessionSpool>)
        })
    }

    fn keys(&self) -> BoxFuture<'_, Result<Vec<SpoolKey>, Error>> {
        self.0.keys()
    }
}

impl exec::OutputSpool for UnpublishableSpool {
    fn append(&self, chunk: Vec<u8>) -> BoxFuture<'_, Result<(), exec::Error>> {
        self.0.append(chunk)
    }

    fn publish(&self) -> BoxFuture<'_, Result<exec::SpooledOutput, exec::Error>> {
        Box::pin(async move {
            // The script's own empty output still publishes.
            if self.1 && !self.0.tail(1).await.unwrap_or_default().is_empty() {
                return Err(exec::Error::new(exec::ErrorKind::Spool, "disk full"));
            }
            self.0.publish().await
        })
    }
}

impl SessionSpool for UnpublishableSpool {
    fn tail(&self, max: usize) -> BoxFuture<'_, Result<Vec<u8>, Error>> {
        self.0.tail(max)
    }

    fn discard(&self) -> BoxFuture<'_, Result<(), Error>> {
        self.0.discard()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn output_that_cannot_be_published_is_recorded_as_missing() {
    let lost = Command {
        lost: true,
        ..command(failed(), b"gone")
    };
    let mut harness = harness_with(Act::Command(lost), WAIT).await;
    harness.spools = Some(Arc::new(Unpublishable(FsSpools(harness.blob_store()))));
    let end = run(&mut harness).await;
    let unavailable = Some(CaptureLoss::Unavailable);
    assert_eq!(span(&end), (CaptureState::Missing, 0, 0, None, unavailable));
    harness.spools = None;
    assert_reopened(&mut harness, &end, None).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_aborted_at_the_drain_deadline_keeps_what_it_wrote() {
    let mut harness = harness_with(Act::Deaf(b"so far".to_vec()), WAIT).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "run").await;
    wait_events(&handle, |events| {
        events
            .iter()
            .filter(|event| matches!(event, session::SessionEvent::ToolCallStarted(_)))
            .count()
            == 2
    })
    .await;
    wait_spooled(&harness, b"so far").await;
    stop(&handle, StopScope::RunningTurn).await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let recorded = events(&handle).await;
    let end = children(&recorded)[0].clone();
    assert_eq!(end.status, ToolStatus::Interrupted);
    assert!(finished(&recorded)[0].cleanup_incomplete);
    let interrupted = Some(CaptureLoss::Interrupted);
    assert_eq!(
        span(&end),
        (CaptureState::Incomplete, 0, 6, None, interrupted)
    );
    timeout_shutdown(&handle).await;
    assert_reopened(&mut harness, &end, Some(b"so far")).await;
}

/// Waits until some spool holds `bytes`.
async fn wait_spooled(harness: &Harness, bytes: &[u8]) {
    let spools = FsSpools(harness.blob_store());
    let found = async {
        loop {
            for key in spools.keys().await.expect("keys") {
                let spool = spools.open(key).await.expect("spool");
                if spool.tail(64).await.expect("tail") == bytes {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(WAIT, found).await.expect("spooled in time");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_after_the_completion_committed_keeps_its_evidence() {
    let act = Act::Command(command(failed(), b"committed"));
    let mut harness = harness_with(act, WAIT).await;
    let rule = Rule::new(Target::ChildCompleted, Fault::HangAfter);
    harness.store.arm(Arc::clone(&rule));
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "run").await;
    timeout(WAIT, rule.hit.notified()).await.expect("committed");
    harness.crash().await;
    let (handle, _exit) = harness.start().await;
    let ended = children(&events(&handle).await)
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    let [end] = &ended[..] else {
        panic!("one completion, not {}", ended.len());
    };
    assert_eq!(end.status, ToolStatus::Error);
    assert_eq!(span(end), (CaptureState::Complete, 0, 9, Some(9), None));
    timeout_shutdown(&handle).await;
    assert_reopened(&mut harness, end, Some(b"committed")).await;
}

/// How the first of two scripts from one round is cut off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cut {
    SteerInApproval,
    SteerAfterLastChild,
    Denial,
    Stop,
}

/// Two scripts in one round; the second must never run once the first was cut off.
async fn cut_first_of_two(cut: Cut) {
    let mut round = script_round("a", json!([["ask", "{}"]]));
    round.pop();
    round.extend(script_round("b", json!([["effect", "{}"]])));
    let scripts: Vec<Vec<Step>> = vec![round, text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let gate = Arc::new(Semaphore::new(0));
    let (ask_effect, act) = if cut == Cut::SteerAfterLastChild {
        (Effect::ReadWorkspace, Act::Gate(Arc::clone(&gate)))
    } else {
        (Effect::WriteWorkspace, Act::Reply)
    };
    let effect = Arc::new(FakeTool::new(
        "effect",
        EffectSet::from(Effect::ReadWorkspace),
        Act::Reply,
    ));
    harness.with_tools(vec![tool("ask", ask_effect, act), Arc::clone(&effect) as _]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "two").await;
    let open = wait_events(&handle, |events| {
        events.iter().any(|event| match event {
            session::SessionEvent::ApprovalRequested(_) => true,
            session::SessionEvent::ToolCallStarted(started) => {
                requested(events).first().map(|r| r.tool_call_id) == Some(started.tool_call_id)
            }
            _ => false,
        })
    })
    .await;
    let approval = open.iter().find_map(|event| match event {
        session::SessionEvent::ApprovalRequested(request) => Some(request.approval_id),
        _ => None,
    });
    let answer = |decision| crate::RespondApprovalRequest {
        decision,
        ..super::super::approval::approve(
            approval.expect("approval"),
            super::super::fixtures::device(),
        )
    };
    match cut {
        Cut::SteerInApproval => {
            steer(&handle, "wait").await;
            let approve = answer(session::ApprovalDecision::Approve { remember: None });
            // The steer may have closed the approval already.
            let _late = handle.respond_approval(approve).await;
        }
        Cut::SteerAfterLastChild => {
            steer(&handle, "wait").await;
            gate.add_permits(1);
        }
        Cut::Denial => {
            let deny = answer(session::ApprovalDecision::Deny { reason: None });
            handle.respond_approval(deny).await.expect("denied");
        }
        Cut::Stop => {
            stop(&handle, StopScope::RunningTurn).await;
        }
    }
    harness.wait_item(item, ItemState::is_terminal).await;
    let recorded = events(&handle).await;
    assert_eq!(parents(&recorded).len(), 1, "{cut:?}");
    assert_eq!(effect.invoked.load(std::sync::atomic::Ordering::SeqCst), 0);
    let admission = recorded.iter().find_map(|event| match event {
        session::SessionEvent::RoundAdmissionClosed(closed) => Some(closed.admission),
        _ => None,
    });
    let cutoff = match cut {
        Cut::SteerInApproval | Cut::SteerAfterLastChild => event_records::RoundCutoff::Steer,
        Cut::Denial => event_records::RoundCutoff::PermissionDenied,
        Cut::Stop => event_records::RoundCutoff::Stop,
    };
    let admission = admission.expect("admission");
    assert_eq!((admission.admitted, admission.cutoff), (1, Some(cutoff)));
    let steered = recorded
        .iter()
        .filter(|event| matches!(event, session::SessionEvent::SteerDelivered(_)))
        .count();
    let expected = matches!(cut, Cut::SteerInApproval | Cut::SteerAfterLastChild);
    assert_eq!(steered, usize::from(expected), "{cut:?}");
    // The next request pairs only the admitted call.
    if cut != Cut::Stop {
        let requests = harness.provider.requests.lock().expect("lock").clone();
        let last = requests.last().expect("second round").messages();
        let paired = last.iter().any(|message| match message {
            ChatMessage::Assistant { tool_calls, .. } => tool_calls.len() == 1,
            _ => false,
        });
        assert!(paired, "{cut:?}: one admitted call is replayed");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_off_script_keeps_the_next_one_of_its_round_from_running() {
    for cut in [
        Cut::SteerInApproval,
        Cut::SteerAfterLastChild,
        Cut::Denial,
        Cut::Stop,
    ] {
        cut_first_of_two(cut).await;
    }
}
