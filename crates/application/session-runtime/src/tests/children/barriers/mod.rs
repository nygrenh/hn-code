//! A completion held at each point of its commit, raced by everything that ends a script.
use crate::prelude::*;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use agent::{Effect, EffectSet, re_exports::BoxFuture};
use serde_json::json;
use session::{
    ApprovalDecision, SessionEvent,
    re_exports::{ApprovalId, ApprovalOutcome, BlobRef, MediaType, ToolStatus},
};
use tokio::{
    sync::{Notify, Semaphore},
    task::JoinHandle,
    time::{sleep, timeout},
};
use turn_engine::{TurnConfig, TurnConfigParts};
use work_queue::{FailureClass, ItemState, StateKind, StopScope};

use super::super::{
    approval::approve,
    fixtures::{
        Act, FakeTool, Fault, FsSpools, Harness, Rule, Target, WAIT, config, device, enqueue,
        events, finished, script_round, text_round, wait_events,
    },
    stop::stop,
    turn::timeout_shutdown,
};
use super::{children, parents, tool};
use crate::{
    ActorConfig, RespondApprovalRequest, SessionBlobs, SessionHandle, SessionSpool, SessionSpools,
    SpoolKey,
};

/// Long enough to reach any barrier first.
const BUDGET: Duration = Duration::from_millis(1500);
/// Lets a queued message reach the held actor.
const SETTLE: Duration = Duration::from_millis(50);

/// Whose completion is held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Victim {
    Child,
    Parent,
}

/// Where it is held.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd)]
enum Barrier {
    /// Its result exists, its fact was not sent.
    Unsent,
    /// Its fact waits in the actor's inbox.
    Unaccepted,
    /// Its commit is durable, the engine does not know.
    Unacked,
    /// The engine knows, its spool is still there.
    Unreleased,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cause {
    Stop,
    Budget,
    Shutdown,
    ParentAbort,
}

/// Holds one call until released, once armed.
#[derive(Default)]
struct Hold {
    armed: AtomicBool,
    reached: Notify,
    release: Notify,
}

impl Hold {
    async fn pass(&self) {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.reached.notify_one();
            self.release.notified().await;
        }
    }
}

struct HeldBlobs(Arc<dyn SessionBlobs>, Arc<Hold>);

impl SessionBlobs for HeldBlobs {
    fn put(&self, media_type: MediaType, bytes: Vec<u8>) -> BoxFuture<'_, Result<BlobRef, Error>> {
        Box::pin(async move {
            self.1.pass().await;
            self.0.put(media_type, bytes).await
        })
    }

    fn read_prefix(
        &self,
        blob: &BlobRef,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        self.0.read_prefix(blob, max_bytes)
    }
}

struct HeldSpools(FsSpools, Arc<Hold>);

struct HeldSpool(Arc<dyn SessionSpool>, Arc<Hold>);

impl SessionSpools for HeldSpools {
    fn open(&self, key: SpoolKey) -> BoxFuture<'_, Result<Arc<dyn SessionSpool>, Error>> {
        Box::pin(async move {
            let spool = self.0.open(key).await?;
            Ok(Arc::new(HeldSpool(spool, Arc::clone(&self.1))) as Arc<dyn SessionSpool>)
        })
    }

    fn keys(&self) -> BoxFuture<'_, Result<Vec<SpoolKey>, Error>> {
        self.0.keys()
    }
}

impl exec::OutputSpool for HeldSpool {
    fn append(&self, chunk: Vec<u8>) -> BoxFuture<'_, Result<(), exec::Error>> {
        self.0.append(chunk)
    }

    fn publish(&self) -> BoxFuture<'_, Result<exec::SpooledOutput, exec::Error>> {
        self.0.publish()
    }
}

impl SessionSpool for HeldSpool {
    fn tail(&self, max: usize) -> BoxFuture<'_, Result<Vec<u8>, Error>> {
        self.0.tail(max)
    }

    fn discard(&self) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            self.1.pass().await;
            self.0.discard().await
        })
    }
}

fn limits(budget: Duration) -> ActorConfig {
    config(|parts| {
        parts.stop_drain_deadline = WAIT;
        parts.turn = TurnConfig::try_new(TurnConfigParts {
            stop_drain_deadline: WAIT,
            turn_active_budget: budget,
            ..TurnConfigParts::default()
        })
        .expect("turn config");
    })
}

/// Whether the script's success was accepted before `cause`.
fn accepted(victim: Victim, barrier: Barrier, cause: Cause) -> bool {
    victim == Victim::Parent
        && match barrier {
            Barrier::Unsent => false,
            Barrier::Unaccepted => cause == Cause::Budget,
            Barrier::Unacked | Barrier::Unreleased => true,
        }
}

fn first_script(victim: Victim, cause: Cause) -> serde_json::Value {
    let mut calls = vec![["read", "{}"]];
    if victim == Victim::Child {
        // Keeps the script open; an approval would pause the budget.
        let other = if cause == Cause::ParentAbort {
            "ask"
        } else {
            "wait"
        };
        calls.push([other, "{}"]);
    }
    json!({"put": 1, "calls": calls})
}

fn follow_up(kept: bool) -> serde_json::Value {
    if kept {
        json!({"load": 1})
    } else {
        json!({"absent": true})
    }
}

fn pending(events: &[SessionEvent]) -> Option<ApprovalId> {
    events.iter().find_map(|event| match event {
        SessionEvent::ApprovalRequested(request) => Some(request.approval_id),
        _ => None,
    })
}

/// Starts `cause`; a held actor answers it only after the release.
fn strike(cause: Cause, handle: &SessionHandle, approval: Option<ApprovalId>) -> JoinHandle<()> {
    let handle = handle.clone();
    tokio::spawn(async move {
        match cause {
            Cause::Stop => {
                stop(&handle, StopScope::RunningTurn).await;
            }
            Cause::Budget => {}
            Cause::Shutdown => timeout_shutdown(&handle).await,
            Cause::ParentAbort => {
                let deny = RespondApprovalRequest {
                    decision: ApprovalDecision::Deny { reason: None },
                    ..approve(approval.expect("pending approval"), device())
                };
                handle.respond_approval(deny).await.expect("denied");
            }
        }
    })
}

async fn race(victim: Victim, barrier: Barrier, cause: Cause) {
    let case = format!("{victim:?} {barrier:?} {cause:?}");
    let kept = accepted(victim, barrier, cause);
    let mut scripts = vec![script_round("first", first_script(victim, cause))];
    if cause == Cause::ParentAbort {
        scripts.push(text_round("went on"));
    }
    scripts.push(script_round("second", follow_up(kept)));
    scripts.push(text_round("done"));
    let budget = if cause == Cause::Budget {
        BUDGET
    } else {
        6 * WAIT
    };
    let mut harness = Harness::new(scripts, limits(budget)).await;
    let gate = Arc::new(Semaphore::new(0));
    let read = Arc::new(FakeTool::new(
        "read",
        EffectSet::from(Effect::ReadWorkspace),
        Act::Gate(Arc::clone(&gate)),
    ));
    harness.with_tools(vec![
        Arc::clone(&read) as _,
        tool("wait", Effect::ReadWorkspace, Act::SpoolAndHang(Vec::new())),
        tool("ask", Effect::WriteWorkspace, Act::Reply),
    ]);
    let (blobs, spools) = (Arc::new(Hold::default()), Arc::new(Hold::default()));
    harness.blobs = Some(Arc::new(HeldBlobs(harness.blob_port(), Arc::clone(&blobs))));
    let fs_spools = FsSpools(harness.blob_store());
    harness.spools = Some(Arc::new(HeldSpools(fs_spools, Arc::clone(&spools))));
    let (handle, _exit) = harness.start().await;
    let first = enqueue(&handle, "first").await;

    let started = if victim == Victim::Child { 3 } else { 2 };
    let asks = cause == Cause::ParentAbort;
    let ready = wait_events(&handle, |events| {
        let begun = |event: &&SessionEvent| matches!(event, SessionEvent::ToolCallStarted(_));
        events.iter().filter(begun).count() == started - usize::from(asks)
            && pending(events).is_some() == asks
    })
    .await;
    let approval = pending(&ready);
    // The budget began before this.
    let began = tokio::time::Instant::now();

    // Bring the victim to its barrier.
    let release = Arc::new(Notify::new());
    let mut second = None;
    let parent_sealing = victim == Victim::Parent && barrier <= Barrier::Unaccepted;
    if parent_sealing {
        blobs.armed.store(true, Ordering::SeqCst);
        gate.add_permits(1);
        timeout(WAIT, blobs.reached.notified()).await.expect(&case);
    }
    match barrier {
        Barrier::Unsent => {}
        Barrier::Unaccepted => {
            let hold = Rule::new(Target::Nth(0), Fault::HoldBefore(Arc::clone(&release)));
            harness.store.arm(Arc::clone(&hold));
            let handle = handle.clone();
            second = Some(tokio::spawn(
                async move { enqueue(&handle, "second").await },
            ));
            timeout(WAIT, hold.hit.notified()).await.expect(&case);
            gate.add_permits(1);
            blobs.release.notify_one();
            sleep(SETTLE).await;
        }
        Barrier::Unacked => {
            let target = match victim {
                Victim::Child => Target::ChildCompleted,
                Victim::Parent => Target::ParentCompleted,
            };
            let hold = Rule::new(target, Fault::HoldAfter(Arc::clone(&release)));
            harness.store.arm(Arc::clone(&hold));
            gate.add_permits(1);
            timeout(WAIT, hold.hit.notified()).await.expect(&case);
        }
        Barrier::Unreleased => {
            if victim == Victim::Parent {
                // The child's own spool goes first.
                gate.add_permits(1);
                let ended = |events: &[SessionEvent]| !children(events).is_empty();
                blobs.armed.store(true, Ordering::SeqCst);
                timeout(WAIT, blobs.reached.notified()).await.expect(&case);
                wait_events(&handle, ended).await;
                spools.armed.store(true, Ordering::SeqCst);
                blobs.release.notify_one();
            } else {
                spools.armed.store(true, Ordering::SeqCst);
                gate.add_permits(1);
            }
            timeout(WAIT, spools.reached.notified()).await.expect(&case);
        }
    }
    let struck = strike(cause, &handle, approval);
    if cause == Cause::Budget {
        tokio::time::sleep_until(began + BUDGET + SETTLE).await;
    } else {
        sleep(SETTLE).await;
    }
    gate.add_permits(1);
    blobs.release.notify_one();
    spools.release.notify_one();
    release.notify_one();
    timeout(WAIT, struck).await.expect(&case).expect(&case);

    // A queued follow-up turn sees the store the first script left.
    let row = harness.wait_item(first, ItemState::is_terminal).await;
    let expected = match cause {
        Cause::Stop => StateKind::Stopped,
        Cause::Budget => StateKind::Failed,
        Cause::Shutdown => StateKind::Interrupted,
        Cause::ParentAbort => StateKind::Succeeded,
    };
    assert_eq!(row.state().kind(), expected, "{case}");
    let handle = if cause == Cause::Shutdown {
        harness.start().await.0
    } else {
        handle
    };
    let second = match second {
        Some(second) => timeout(WAIT, second).await.expect(&case).expect(&case),
        None => enqueue(&handle, "second").await,
    };
    let row = harness.wait_item(second, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded, "{case}");

    let recorded = events(&handle).await;
    assert_closed_once(&recorded, &case);
    let ended = parents(&recorded);
    assert_eq!(ended.len(), 2, "{case}");
    assert_eq!(ended[0].status == ToolStatus::Ok, kept, "{case}");
    assert_eq!(ended[0].store_manifest.is_some(), kept, "{case}");
    assert_eq!(ended[1].status, ToolStatus::Ok, "{case}: wrong store");
    assert_eq!(read.invoked.load(Ordering::SeqCst), 1, "{case}: ran again");
    if cause == Cause::Budget {
        assert!(matches!(
            finished(&recorded)[0].end,
            session::TurnEnd::Failed {
                class: FailureClass::TurnBudgetExceeded,
                ..
            }
        ));
    }

    timeout_shutdown(&handle).await;
    assert!(harness.resources.all_released(), "{case}");
    assert!(!harness.operations.is_active(), "{case}");
    let left = harness.blob_store().spool_keys().await.expect("spools");
    assert!(left.is_empty(), "{case}");
    let (handle, _exit) = harness.start().await;
    assert_eq!(events(&handle).await.len(), recorded.len(), "{case}");
}

/// Every call and turn has one end, children before their script.
fn assert_closed_once(events: &[SessionEvent], case: &str) {
    let mut open = std::collections::BTreeSet::new();
    let mut parent_of = std::collections::BTreeMap::new();
    let mut turns = 0_usize;
    for event in events {
        match event {
            SessionEvent::ToolCallRequested(request) => {
                assert!(open.insert(request.tool_call_id), "{case}");
                if let Some(parent) = request.origin.parent() {
                    parent_of.insert(request.tool_call_id, parent);
                }
            }
            SessionEvent::ToolCallCompleted(end) => {
                assert!(open.remove(&end.tool_call_id), "{case}: closed twice");
                let orphan = open
                    .iter()
                    .any(|call| parent_of.get(call) == Some(&end.tool_call_id));
                assert!(!orphan, "{case}: a child outlived its script");
            }
            SessionEvent::TurnStarted(_) => turns += 1,
            SessionEvent::TurnFinished(_) => {
                assert!(open.is_empty(), "{case}");
                turns -= 1;
            }
            _ => {}
        }
    }
    assert_eq!((open.len(), turns), (0, 0), "{case}");
}

async fn race_all(barrier: Barrier) {
    let mut races = Vec::new();
    for victim in [Victim::Child, Victim::Parent] {
        for cause in [
            Cause::Stop,
            Cause::Budget,
            Cause::Shutdown,
            Cause::ParentAbort,
        ] {
            // A script that returned can no longer abort.
            if victim == Victim::Child || cause != Cause::ParentAbort {
                races.push(race(victim, barrier, cause));
            }
        }
    }
    futures_util::future::join_all(races).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_before_the_completion_is_sent_closes_everything_once() {
    race_all(Barrier::Unsent).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_before_the_completion_is_accepted_closes_everything_once() {
    race_all(Barrier::Unaccepted).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_between_commit_and_ack_keeps_the_committed_completion() {
    race_all(Barrier::Unacked).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_before_the_spool_is_released_keeps_the_committed_completion() {
    race_all(Barrier::Unreleased).await;
}

/// The budget pauses while an approval waits, so it can only expire as one is committed.
#[tokio::test(flavor = "multi_thread")]
async fn a_budget_that_expires_as_an_approval_opens_cancels_it_as_a_stop_does() {
    let calls = json!([["wait", "{}"], ["ask", "{}"]]);
    let mut harness = Harness::new(vec![script_round("ask", calls)], limits(BUDGET)).await;
    harness.with_tools(vec![
        tool("wait", Effect::ReadWorkspace, Act::SpoolAndHang(Vec::new())),
        tool("ask", Effect::WriteWorkspace, Act::Reply),
    ]);
    let release = Arc::new(Notify::new());
    let fault = Fault::HoldAfter(Arc::clone(&release));
    let hold = Rule::new(Target::ApprovalRequested, fault);
    harness.store.arm(Arc::clone(&hold));
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "ask").await;
    timeout(WAIT, hold.hit.notified()).await.expect("requested");
    sleep(BUDGET).await;
    release.notify_one();
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), StateKind::Failed);
    let events = events(&handle).await;
    let outcome = events.iter().find_map(|event| match event {
        SessionEvent::ApprovalResolved(resolved) => Some(resolved.resolution.outcome()),
        _ => None,
    });
    assert_eq!(outcome, Some(ApprovalOutcome::CancelledByStop));
    let ended = children(&events);
    assert!(ended.iter().all(|end| end.status == ToolStatus::Cancelled));
    assert_eq!(parents(&events)[0].status, ToolStatus::Cancelled);
}
