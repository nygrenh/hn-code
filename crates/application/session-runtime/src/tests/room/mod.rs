//! Summaries a turn writes by itself, through the actor: when one is due and when the provider
//! refuses a request for its size.
use crate::prelude::*;

use std::sync::{Arc, atomic::Ordering};

use agent::ChatMessage;
use session::{
    Anchor, RootPlace, SessionEvent, SummaryCause, SummaryFailure, SummaryMethod, TurnRecord,
    re_exports::{Attribution, ItemId, TurnId},
};
use tokio::sync::Notify;
use turn_engine::{ContextBudget, WindowSource};
use work_queue::{FailureClass, ItemState, StateKind, TurnPayload};

use super::{
    branches::{try_submit, turn_lane, turn_of},
    edits::stop_running,
    fixtures::{Exit, Harness, Step, config, enqueue, events, sent, start, text_round, wait_calls},
    steer::steer,
    summaries::{SUMMARY, ended, failed, failures, opening, roots, run, starts, summarise},
};
use crate::SessionHandle;

mod crash;

/// A session of two finished turns with 4 000 tokens each, in a window of which a summary is
/// due at 6 952; `after` are the rounds that follow.
pub(super) async fn filled(after: Vec<Vec<Step>>) -> (Harness, SessionHandle, Exit, [TurnId; 2]) {
    let long = |name: &str| text_round(&format!("{name} {}", "x".repeat(12_000)));
    let mut rounds = vec![long("first"), long("second")];
    rounds.extend(after);
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let models = Arc::get_mut(&mut harness.models).expect("not shared yet");
    models.budget = ContextBudget::of_window(12_000, WindowSource::User, 9_000);
    let (handle, exit) = harness.start().await;
    let first = run(&harness, &handle, "tidy up").await;
    let second = run(&harness, &handle, "go on").await;
    (harness, handle, exit, [first, second])
}

/// From now on the window is believed to be large.
fn unlimited(harness: &Harness) {
    let mut switched = harness.models.switched.lock().expect("lock");
    *switched = Some(("fake-model", ContextBudget::default()));
}

fn refused() -> Vec<Step> {
    vec![Step::Fail(agent::ErrorKind::ContextTooLarge, "too long")]
}

fn no_credit() -> Vec<Step> {
    vec![Step::Fail(agent::ErrorKind::Billing, "no credit")]
}

fn cause(events: &[SessionEvent]) -> &SummaryCause {
    let mut causes = events.iter().filter_map(|event| match event {
        SessionEvent::ContextSummaryStarted(run) => Some(&run.cause),
        _ => None,
    });
    causes.next_back().expect("a run")
}

/// What the model of the newest request reads, as one text.
fn last_request(harness: &Harness) -> String {
    let requests = harness.provider.requests.lock().expect("lock");
    sent(requests.last().expect("a request"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_due_summary_belongs_to_the_turn_and_replaces_what_it_covers() {
    let after = vec![text_round(SUMMARY), text_round("done")];
    let (harness, handle, _exit, [first, second]) = filled(after).await;
    let trips = harness.resources.active_requests.load(Ordering::SeqCst);
    let item = enqueue(&handle, "and now?").await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    let all = events(&handle).await;
    let turn = turn_of(&all, item);
    assert_eq!(turn.parent_turn_id, Some(second));
    assert_eq!(cause(&all), &SummaryCause::Automatic);
    let [created] = roots(&all)[..] else {
        panic!("one root");
    };
    let head = &created.root.head;
    let place = RootPlace::BeforeRound {
        turn: turn.turn_id,
        round: std::num::NonZeroU32::MIN,
    };
    assert_eq!((head.place, head.anchor), (place, Anchor::Turn(first)));
    let spent = created.run.as_ref().expect("a run");
    assert_eq!((spent.requests, spent.method), (1, SummaryMethod::Whole));

    let requests = harness.provider.requests.lock().expect("lock").clone();
    let (before, summary) = (requests[1].messages(), requests[2].messages());
    assert!(summary.starts_with(before), "the cached start is reused");
    assert!(!sent(&requests[2]).contains("and now?"));
    let next = last_request(&harness);
    assert!(next.contains("and now?") && next.contains("second x") && !next.contains("first x"));
    assert!(opening(&harness).contains(SUMMARY));
    // The summary ran on the turn's permits and kept its place at the server.
    let resources = &harness.resources;
    assert_eq!(resources.active_requests.load(Ordering::SeqCst), trips + 1);
    assert!(resources.all_released());

    // Regenerating starts from the same root, so nothing is written again.
    let again = turn_lane(TurnPayload::Regenerate { turn: turn.turn_id });
    let again = try_submit(&handle, again).await.expect("queued");
    harness.provider.push(text_round("again"));
    assert_eq!(ended(&harness, again).await, ItemState::Succeeded);
    assert!(opening(&harness).contains(SUMMARY));
    assert_eq!(starts(&events(&handle).await), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_summary_with_room_left_does_not_stop_the_answer() {
    let after = vec![no_credit(), text_round("done"), text_round("more")];
    let (harness, handle, _exit, _) = filled(after).await;
    run(&harness, &handle, "and now?").await;
    let all = events(&handle).await;
    let [failure] = failures(&all)[..] else {
        panic!("one failure");
    };
    let class = SummaryFailure::Model(FailureClass::ProviderBilling);
    assert_eq!(failure.failure, class);
    assert!(roots(&all).is_empty());
    // The next message is only a little more, so nothing is tried again.
    run(&harness, &handle, "and then?").await;
    assert_eq!(starts(&events(&handle).await), 1);
    // A person may still ask for one.
    harness.provider.push(text_round(SUMMARY));
    let item = summarise(&handle, None).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_request_is_sent_again_after_a_summary() {
    let (harness, handle, _exit, _) = filled(Vec::new()).await;
    // Nothing warned of it: the window is larger than what the server accepts.
    unlimited(&harness);
    for round in [refused(), text_round(SUMMARY), text_round("done")] {
        harness.provider.push(round);
    }
    let item = enqueue(&handle, "and now?").await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    let all = events(&handle).await;
    assert_eq!(cause(&all), &SummaryCause::Overflow);
    let created = roots(&all)[0];
    assert!(matches!(created.root.head.place,
        RootPlace::BeforeRound { round, .. } if round.get() == 2));
    assert!(last_request(&harness).contains("and now?"));
    assert!(opening(&harness).contains(SUMMARY));
    let finished = all.iter().rev().find_map(|event| match event {
        SessionEvent::TurnFinished(finished) => Some(finished.rounds),
        _ => None,
    });
    assert_eq!(finished, Some(2), "the refused round stays in the record");
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_refusal_ends_the_turn_and_a_retry_starts_from_the_summary() {
    let (harness, handle, _exit, _) = filled(Vec::new()).await;
    unlimited(&harness);
    for round in [refused(), text_round(SUMMARY), refused()] {
        harness.provider.push(round);
    }
    let item = enqueue(&handle, "and now?").await;
    let (class, _) = failed(&harness, item).await;
    assert_eq!(class, FailureClass::ContextTooLarge);
    assert_eq!(
        (
            harness.provider.calls(),
            roots(&events(&handle).await).len()
        ),
        (5, 1)
    );
    // The conversation goes on from the summary.
    harness.provider.push(text_round("done"));
    run(&harness, &handle, "shorter").await;
    assert!(opening(&harness).contains(SUMMARY));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_ends_the_summary_and_the_turn_and_leaves_no_root() {
    let after = vec![vec![start(), Step::Hang]];
    let (harness, handle, _exit, _) = filled(after).await;
    let item = enqueue(&handle, "and now?").await;
    wait_calls(&harness.provider, 3).await;
    stop_running(&handle).await;
    assert_eq!(ended(&harness, item).await.kind(), StateKind::Stopped);
    let all = events(&handle).await;
    assert!(roots(&all).is_empty());
    assert_eq!(failures(&all)[0].failure, SummaryFailure::Stopped);
    assert!(harness.resources.all_released());
    // A stop is no failure of the model, so the next message tries again.
    harness.provider.clear();
    harness.provider.push(text_round(SUMMARY));
    harness.provider.push(text_round("done"));
    run(&harness, &handle, "go on").await;
    assert_eq!(roots(&events(&handle).await).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_during_a_summary_is_in_the_next_request() {
    let go = Arc::new(Notify::new());
    let mut held = vec![Step::Until(Arc::clone(&go))];
    held.extend(text_round(SUMMARY));
    let (harness, handle, _exit, _) = filled(vec![held, text_round("done")]).await;
    let item = enqueue(&handle, "and now?").await;
    wait_calls(&harness.provider, 3).await;
    let steered = steer(&handle, "mind the tests").await;
    go.notify_one();
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    let steered = harness.item(steered).await;
    assert_eq!(steered.state().kind(), StateKind::Delivered);
    assert!(last_request(&harness).contains("mind the tests"));
    assert_eq!(harness.provider.calls(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_longer_than_the_window_is_never_sent() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    let models = Arc::get_mut(&mut harness.models).expect("not shared yet");
    models.budget = ContextBudget::of_window(5_000, WindowSource::User, 4_000);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, &"m".repeat(15_000)).await;
    let expected = "This message alone is larger than the model can read. Save it as a file in \
                    the project and mention the file.";
    assert_eq!(
        failed(&harness, item).await,
        (FailureClass::ContextTooLarge, expected.to_owned())
    );
    assert_eq!(harness.provider.calls(), 0);
}
