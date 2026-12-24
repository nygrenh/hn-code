//! `/summarise` through the actor: the run, its refusals, its failures and its place in the
//! queue.
use crate::prelude::*;

use std::sync::atomic::Ordering;

use agent::{ChatMessage, FinishReason, ModelEvent};
use event_records::ToolStatus;
use serde_json::json;
use session::{
    Anchor, ContextRootCreated, ContextSummaryFailed, RootPlace, RootSeed, SessionEvent,
    SummaryCause, SummaryFailure, SummaryMethod,
    re_exports::{Content, ItemId, SummaryFocus, TurnId},
};
use turn_engine::{ContextBudget, WindowSource};
use work_queue::{FailureClass, ItemState, PlanStart, StateKind, StopScope, TurnPayload};

use super::{
    branches::{try_submit, turn_lane, turn_of},
    edits::stop_running,
    fixtures::{
        Harness, Step, config, delta, enqueue, events, hanging_round, script_round, start,
        text_round, wait_calls,
    },
    plans,
    retry::try_retry,
    stop::stop,
};
use crate::SessionHandle;

mod crash;
mod undo;

pub(super) const SUMMARY: &str = "## Goal\nTidy.\n## What the user asked for\nTidying.\n## Decisions\nNone\n\
## State of the work\nHalf done.\n## Files\na.rs\n## Open steps\nThe rest.\n## Useful results\nNone";

pub(super) fn long_round(name: &str) -> Vec<Step> {
    text_round(&format!("{name} {}", "x".repeat(6_000)))
}

/// A session of two finished turns; `after` are the rounds that follow.
async fn talked(after: Vec<Vec<Step>>) -> (Harness, SessionHandle, [TurnId; 2]) {
    let mut rounds = vec![long_round("first"), long_round("second")];
    rounds.extend(after);
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let first = run(&harness, &handle, "tidy up").await;
    let second = run(&harness, &handle, "go on").await;
    (harness, handle, [first, second])
}

async fn run(harness: &Harness, handle: &SessionHandle, text: &str) -> TurnId {
    let item = enqueue(handle, text).await;
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    turn_of(&events(handle).await, item).turn_id
}

pub(super) async fn summarise(handle: &SessionHandle, focus: Option<&str>) -> ItemId {
    let focus = focus.map(|focus| SummaryFocus::new(focus).expect("fits"));
    let command = turn_lane(TurnPayload::Summarise { focus });
    try_submit(handle, command).await.expect("queued")
}

/// How an item ended.
async fn ended(harness: &Harness, item: ItemId) -> ItemState {
    let row = harness.wait_item(item, ItemState::is_terminal).await;
    row.state().clone()
}

/// The class and message an item failed with.
async fn failed(harness: &Harness, item: ItemId) -> (FailureClass, String) {
    let state = ended(harness, item).await;
    let ItemState::Failed { class, message } = state else {
        panic!("it failed: {state:?}");
    };
    let message = message.map(|message| message.as_str().to_owned());
    (class, message.unwrap_or_default())
}

fn roots(events: &[SessionEvent]) -> Vec<&ContextRootCreated> {
    let roots = events.iter().filter_map(|event| match event {
        SessionEvent::ContextRootCreated(root) => Some(&**root),
        _ => None,
    });
    roots.collect()
}

fn failures(events: &[SessionEvent]) -> Vec<&ContextSummaryFailed> {
    let failures = events.iter().filter_map(|event| match event {
        SessionEvent::ContextSummaryFailed(failed) => Some(&**failed),
        _ => None,
    });
    failures.collect()
}

fn starts(events: &[SessionEvent]) -> usize {
    let started = |event: &&SessionEvent| matches!(event, SessionEvent::ContextSummaryStarted(_));
    events.iter().filter(started).count()
}

/// The first message of the newest request.
fn opening(harness: &Harness) -> String {
    let requests = harness.provider.requests.lock().expect("lock");
    match requests.last().expect("a request").messages().first() {
        Some(ChatMessage::User { text }) => text.clone(),
        other => panic!("a user message, not {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_summary_replaces_what_it_covers_in_later_requests() {
    let after = vec![text_round(SUMMARY), text_round("done")];
    let (harness, handle, [first, second]) = talked(after).await;
    let item = summarise(&handle, Some("the parser")).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);

    let all = events(&handle).await;
    let started = all.iter().find_map(|event| match event {
        SessionEvent::ContextSummaryStarted(started) => Some(&**started),
        _ => None,
    });
    let started = started.expect("a start");
    assert_eq!(started.item_id, item);
    assert_eq!(started.writer.model.as_str(), "fake-model");
    assert!(started.tokens_before > 0);
    assert!(
        matches!(&started.cause, SummaryCause::Command { focus: Some(focus) }
        if focus.as_str() == "the parser")
    );
    let [created] = roots(&all)[..] else {
        panic!("one root");
    };
    let head = &created.root.head;
    assert_eq!(
        (head.place, head.anchor),
        (RootPlace::AfterTurn(second), Anchor::Turn(first))
    );
    assert_eq!(
        created.root.kept.as_slice().len(),
        1,
        "the covered message stays"
    );
    let RootSeed::Summary { summary, text, .. } = &created.root.seed else {
        panic!("a summary");
    };
    assert_eq!(*summary, started.summary_id);
    assert!(matches!(text, Content::Inline(text) if text.as_str() == SUMMARY));
    let spent = created.run.as_ref().expect("a run");
    assert_eq!(
        (spent.requests, spent.method, spent.usage.input),
        (1, SummaryMethod::Whole, 10)
    );

    run(&harness, &handle, "and now?").await;
    let opening = opening(&harness);
    assert!(opening.contains(SUMMARY) && opening.contains("tidy up"));
    let requests = harness.provider.requests.lock().expect("lock");
    let replies: Vec<_> = requests[3]
        .messages()
        .iter()
        .filter_map(|message| match message {
            ChatMessage::Assistant { blocks, .. } => blocks.first().map(|block| block.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(replies.len(), 1, "only the last reply stays");
    assert!(replies[0].starts_with("second x"));
    let asked = requests[2].messages();
    let (question, conversation) = asked.split_last().expect("messages");
    assert_eq!(conversation[..3], requests[1].messages()[..3]);
    assert!(matches!(question, ChatMessage::User { text }
        if text.ends_with("pay special attention to: the parser")));
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_summary_is_stored_whole() {
    let long = format!("{SUMMARY}\n{}", "y".repeat(30_000));
    let mut rounds = vec![text_round(&"x".repeat(20_000)); 4];
    rounds.extend([text_round(&long), text_round("done")]);
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    for text in ["a", "b", "c", "d"] {
        run(&harness, &handle, text).await;
    }
    let item = summarise(&handle, None).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    let all = events(&handle).await;
    assert!(
        matches!(&roots(&all)[0].root.seed, RootSeed::Summary { text: Content::Blob { blob, .. }, .. }
        if blob.size == long.len() as u64)
    );
    run(&harness, &handle, "c").await;
    assert!(opening(&harness).contains(&long));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_paid_for_when_there_is_nothing_to_summarise() {
    let mut harness = Harness::new(vec![text_round("hi")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let nothing = (
        FailureClass::Rejected,
        "There is nothing new to summarise. The newest response always stays as it is, so try again after the next one.".to_owned(),
    );
    let item = summarise(&handle, None).await;
    assert_eq!(failed(&harness, item).await, nothing, "no turn yet");
    run(&harness, &handle, "a").await;
    let item = summarise(&handle, None).await;
    assert_eq!(failed(&harness, item).await, nothing, "the last step stays");
    run(&harness, &handle, "b").await;
    let item = summarise(&handle, None).await;
    let short = "This conversation is too short: a summary would not free any space. Try again when it is longer.";
    assert_eq!(
        failed(&harness, item).await,
        (FailureClass::Rejected, short.to_owned())
    );
    harness.models.no_profile.store(true, Ordering::SeqCst);
    let item = summarise(&handle, None).await;
    let none = "No model is selected.".to_owned();
    assert_eq!(
        failed(&harness, item).await,
        (FailureClass::NoProfile, none)
    );
    assert_eq!(
        (harness.provider.calls(), starts(&events(&handle).await)),
        (2, 0)
    );
    assert!(harness.resources.all_released());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_smaller_model_is_refused_with_both_names_and_the_old_one_is_not() {
    let (harness, handle, _) = talked(vec![text_round(SUMMARY)]).await;
    let small = ContextBudget::new(12_000).with_window(3_000, WindowSource::User);
    *harness.models.switched.lock().expect("lock") = Some(("small", small));
    let item = summarise(&handle, None).await;
    let refused =
        "This conversation does not fit small. Switch back to fake-model to summarise it.";
    assert_eq!(
        failed(&harness, item).await,
        (FailureClass::Rejected, refused.to_owned())
    );
    assert_eq!(harness.provider.calls(), 2);
    let large = ContextBudget::new(1 << 20);
    *harness.models.switched.lock().expect("lock") = Some(("other", large));
    let item = summarise(&handle, None).await;
    assert_eq!(
        ended(&harness, item).await,
        ItemState::Succeeded,
        "it fits this one"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_command_waits_and_then_has_nothing_to_do() {
    let mut held = vec![start()];
    held.push(Step::Hang);
    let (harness, handle, _) = talked(vec![held, text_round(SUMMARY), text_round("done")]).await;
    let stopped = summarise(&handle, None).await;
    wait_calls(&harness.provider, 3).await;
    let next = summarise(&handle, None).await;
    let second = summarise(&handle, None).await;
    let message = enqueue(&handle, "go on").await;
    assert_eq!(harness.item(next).await.state(), &ItemState::Queued);
    assert_eq!(harness.item(message).await.state(), &ItemState::Queued);
    stop_running(&handle).await;
    assert_eq!(ended(&harness, stopped).await.kind(), StateKind::Stopped);
    assert_eq!(ended(&harness, next).await, ItemState::Succeeded);
    assert_eq!(
        failed(&harness, second).await.1,
        "There is nothing new to summarise. The newest response always stays as it is, so try again after the next one."
    );
    assert_eq!(ended(&harness, message).await, ItemState::Succeeded);
    assert!(
        opening(&harness).contains(SUMMARY),
        "the message came after the summary"
    );
    let all = events(&handle).await;
    assert_eq!(
        (starts(&all), roots(&all).len(), failures(&all).len()),
        (2, 1, 1)
    );
    assert_eq!(failures(&all)[0].failure, SummaryFailure::Stopped);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_waits_for_the_running_turn_and_can_be_cancelled() {
    let (harness, handle, _) = talked(vec![hanging_round(&["busy"])]).await;
    let running = enqueue(&handle, "work").await;
    wait_calls(&harness.provider, 3).await;
    let item = summarise(&handle, None).await;
    assert_eq!(harness.item(item).await.state(), &ItemState::Queued);
    stop(&handle, StopScope::Item(item)).await;
    assert_eq!(ended(&harness, item).await.kind(), StateKind::Cancelled);
    stop_running(&handle).await;
    ended(&harness, running).await;
    assert_eq!(starts(&events(&handle).await), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_while_the_model_is_busy_makes_no_request() {
    let (harness, handle, _) = talked(Vec::new()).await;
    let slots = u32::try_from(super::fixtures::SLOTS).expect("small");
    let busy = harness.resources.model.acquire_many(slots).await;
    let item = summarise(&handle, None).await;
    let running = |state: &ItemState| state == &ItemState::Running;
    harness.wait_item(item, running).await;
    stop_running(&handle).await;
    assert_eq!(ended(&harness, item).await.kind(), StateKind::Stopped);
    drop(busy);
    let all = events(&handle).await;
    assert_eq!(
        (failures(&all)[0].requests, harness.provider.calls()),
        (0, 2)
    );
}

/// Runs a summary that fails and returns how, with the conversation as before.
async fn failing(rounds: Vec<Vec<Step>>, requests: u16) -> (SummaryFailure, FailureClass, String) {
    let calls = usize::from(requests);
    let (harness, handle, _) = talked(rounds).await;
    let item = summarise(&handle, None).await;
    let (class, message) = failed(&harness, item).await;
    let all = events(&handle).await;
    assert!(roots(&all).is_empty());
    let [event] = failures(&all)[..] else {
        panic!("one failure");
    };
    assert_eq!(
        (event.requests, harness.provider.calls()),
        (requests, 2 + calls)
    );
    assert_eq!(
        event.message.as_ref().map(|text| text.as_str()),
        Some(message.as_str())
    );
    // The next message reads the whole conversation, and the command can be repeated.
    harness.provider.clear();
    harness.provider.push(text_round("ok"));
    harness.provider.push(text_round(SUMMARY));
    run(&harness, &handle, "go on").await;
    assert!(opening(&harness).starts_with("tidy up") || opening(&harness).ends_with("tidy up"));
    let again = try_retry(&handle, item).await.expect("retried").item.id();
    assert_eq!(ended(&harness, again).await, ItemState::Succeeded);
    (event.failure, class, message)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_error_ends_the_run_with_its_class() {
    let fails = vec![Step::Fail(agent::ErrorKind::Billing, "no credit")];
    let (failure, class, _) = failing(vec![fails], 1).await;
    assert_eq!(
        failure,
        SummaryFailure::Model(FailureClass::ProviderBilling)
    );
    assert_eq!(class, FailureClass::ProviderBilling);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_no_summary_is_asked_for_once_more() {
    let cut = vec![
        start(),
        delta(SUMMARY),
        Step::Event(ModelEvent::Finish {
            reason: FinishReason::MaxTokens,
        }),
    ];
    let cases = [
        text_round(""),
        cut,
        text_round("I will go on with the work."),
        script_round("c1", json!({"list": true})),
    ];
    for bad in cases {
        let (failure, class, message) = failing(vec![bad.clone(), bad], 2).await;
        assert_eq!(failure, SummaryFailure::UnusableAnswer);
        assert_eq!(class, FailureClass::SummaryFailed);
        assert!(
            message.starts_with("the model wrote no usable summary: "),
            "{message}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_summary_longer_than_what_it_replaces_is_not_used() {
    let long = text_round(&format!("{SUMMARY}\n{}", "y".repeat(9_000)));
    let (failure, class, message) = failing(vec![long], 1).await;
    assert_eq!(
        (failure, class),
        (SummaryFailure::NotSmaller, FailureClass::SummaryFailed)
    );
    assert_eq!(
        message,
        "the summary would not be shorter than what it replaces"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_still_reads_results_from_before_a_summary() {
    let rounds = vec![
        script_round("old", json!({"put": "x"})),
        long_round("first"),
        long_round("second"),
        text_round(SUMMARY),
    ];
    let mut harness = Harness::new(rounds, config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    run(&harness, &handle, "a").await;
    run(&harness, &handle, "b").await;
    let item = summarise(&handle, None).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    let old = events(&handle).await.iter().find_map(|event| match event {
        SessionEvent::ToolCallCompleted(end) => Some(end.tool_call_id.to_string()),
        _ => None,
    });
    harness
        .provider
        .push(script_round("new", json!({"read": old.expect("a script")})));
    harness.provider.push(text_round("done"));
    run(&harness, &handle, "c").await;
    let all = events(&handle).await;
    let ends = all.iter().filter_map(|event| match event {
        SessionEvent::ToolCallCompleted(end) if end.child_digest.is_some() => Some(end.status),
        _ => None,
    });
    assert_eq!(ends.collect::<Vec<_>>(), [ToolStatus::Ok, ToolStatus::Ok]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_started_fresh_stays_whole_after_a_summary() {
    let rounds = vec![
        long_round("work"),
        long_round("more"),
        text_round(SUMMARY),
        text_round("ok"),
    ];
    let (harness, handle, leaf, plan) = plans::planned(rounds).await;
    let item = plans::accept(&handle, plan, leaf, PlanStart::Fresh).await;
    ended(&harness, item).await;
    run(&harness, &handle, "go on").await;
    let item = summarise(&handle, None).await;
    assert_eq!(ended(&harness, item).await, ItemState::Succeeded);
    let all = events(&handle).await;
    let [fresh, summary] = roots(&all)[..] else {
        panic!("a plan's root and a summary's");
    };
    assert_eq!(summary.root.head.previous, Some(fresh.root.head.id));
    assert!(
        matches!(summary.root.seed, RootSeed::Summary { carried_plan, .. }
        if carried_plan == Some(plan))
    );
    // The note that started the work is the system's, so it is not kept as the user's.
    assert!(summary.root.kept.as_slice().is_empty());
    run(&harness, &handle, "and now?").await;
    let opening = opening(&harness);
    assert!(opening.contains(plans::BODY) && opening.contains(SUMMARY));
}
