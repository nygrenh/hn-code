//! Context usage: what is measured, when, and who gets it.
use crate::prelude::*;

use std::sync::{Arc, atomic::Ordering};

use session::re_exports::{ProfileId, TurnId};
use tokio::time::{Duration, sleep, timeout};
use turn_engine::{ASSUMED_BYTES_PER_TOKEN, ContextBudget, TokenBasis, WindowSource};
use work_queue::{ItemState, ProfileChoice, SetPolicy, TimeoutChoice, TurnPayload};

use super::{
    branches::{try_submit, turn_lane, turn_of},
    edits::stop_running,
    fixtures::{
        Harness, WAIT, config, enqueue, events, hanging_round, next, subscribe, text_round,
        wait_calls,
    },
};
use crate::{
    ContextUsageView, DeltaMode, ErrorKind, SessionHandle, Subscription, SubscriptionItem,
};

mod feed;

const WINDOW: u64 = 100_000;

async fn harness(rounds: Vec<Vec<super::fixtures::Step>>) -> Harness {
    let config = config(|parts| parts.usage_interval = Duration::from_millis(20));
    let mut harness = Harness::new(rounds, config).await;
    let models = Arc::get_mut(&mut harness.models).expect("no other user");
    models.budget = ContextBudget::new(1 << 20).with_window(WINDOW, WindowSource::User);
    harness
}

/// The next value for which `wanted` holds.
async fn usage_where(
    subscription: &mut Subscription,
    wanted: impl Fn(&ContextUsageView) -> bool,
) -> ContextUsageView {
    loop {
        if let SubscriptionItem::Usage(usage) = next(subscription).await
            && wanted(&usage)
        {
            return *usage;
        }
    }
}

async fn run(harness: &Harness, handle: &SessionHandle, text: &str) -> TurnId {
    let item = enqueue(handle, text).await;
    harness.wait_item(item, ItemState::is_terminal).await;
    turn_of(&events(handle).await, item).turn_id
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscriber_gets_one_value_after_live_and_one_when_a_turn_moves_it() {
    let mut harness = harness(vec![text_round("hello")]).await;
    let (handle, _exit) = harness.start().await;
    let mut watcher = subscribe(&handle, 0, None, DeltaMode::Off).await;
    while !matches!(next(&mut watcher).await, SubscriptionItem::Live { .. }) {}
    assert!(matches!(
        next(&mut watcher).await,
        SubscriptionItem::Status(_)
    ));
    let empty = usage_where(&mut watcher, |_| true).await;
    assert_eq!((empty.leaf, empty.root), (None, None));
    assert_eq!(empty.usage.used.basis, TokenBasis::Estimated);
    assert!(empty.usage.used_percent().is_some());

    let turn = run(&harness, &handle, "hi").await;
    let after = usage_where(&mut watcher, |usage| {
        usage.leaf == Some(turn) && usage.usage.used.basis != TokenBasis::Estimated
    })
    .await;
    assert!(after.head_seq > empty.head_seq);
    assert_eq!(after.model.as_str(), "fake-model");
}

#[tokio::test(flavor = "multi_thread")]
async fn during_a_request_the_value_is_the_size_of_that_request() {
    let mut harness = harness(vec![hanging_round(&["hm"])]).await;
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "hi").await;
    wait_calls(&harness.provider, 1).await;
    let usage = handle.context_usage().await.expect("measured");
    let sent = harness.provider.requests.lock().expect("lock")[0].input_bytes() as u64;
    let used = usage.expect("a profile").usage.used;
    assert_eq!(used.tokens, sent.div_ceil(ASSUMED_BYTES_PER_TOKEN));
    stop_running(&handle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_subscriber_and_a_branch_switch_get_a_value_for_what_they_see() {
    let mut harness = harness(vec![text_round("one"), text_round("two")]).await;
    let (handle, _exit) = harness.start().await;
    let first = run(&harness, &handle, "a").await;
    let second = run(&harness, &handle, "b").await;
    let head = handle.status().current().head_seq.get();
    let mut watcher = subscribe(&handle, head, None, DeltaMode::Off).await;
    usage_where(&mut watcher, |usage| usage.leaf == Some(second)).await;

    let back = turn_lane(TurnPayload::SetActiveBranch { leaf: first });
    let back = try_submit(&handle, back).await.expect("switch");
    harness.wait_item(back, ItemState::is_terminal).await;
    let short = usage_where(&mut watcher, |usage| usage.leaf == Some(first)).await;

    // After a reconnect the value comes again, although nothing changed.
    drop(watcher);
    let head = handle.status().current().head_seq.get();
    let mut again = subscribe(&handle, head, None, DeltaMode::Off).await;
    let again = usage_where(&mut again, |_| true).await;
    assert_eq!((again.leaf, again.usage), (Some(first), short.usage));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_profile_or_a_changed_one_is_measured_again() {
    let mut harness = harness(vec![text_round("one")]).await;
    let (handle, _exit) = harness.start().await;
    let mut watcher = subscribe(&handle, 0, None, DeltaMode::Off).await;
    usage_where(&mut watcher, |_| true).await;
    let other = ProfileId::from_bytes([5; 16]);
    let change = SetPolicy::new(
        None,
        ProfileChoice::Set(other),
        TimeoutChoice::Keep,
        Vec::new(),
    );
    let change = turn_lane(TurnPayload::SetPolicy(change.expect("a change")));
    try_submit(&handle, change).await.expect("queued");
    usage_where(&mut watcher, |usage| usage.profile_id == other).await;

    let before = harness.models.resolved.load(Ordering::SeqCst);
    handle.refresh_context_usage().expect("asked");
    let deadline = tokio::time::Instant::now() + WAIT;
    while harness.models.resolved.load(Ordering::SeqCst) == before {
        assert!(tokio::time::Instant::now() < deadline, "not measured again");
        sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_measured_without_a_subscriber() {
    let mut harness = harness(vec![text_round("one")]).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "a").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    handle.refresh_context_usage().expect("asked");
    // The actor answered after the refresh, so it has handled it.
    handle.open_script().await.expect("alive");
    sleep(Duration::from_millis(60)).await;
    let resolved = harness.models.resolved.load(Ordering::SeqCst);
    assert_eq!(resolved, 1, "only the turn asked for its model");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_subscriber_gets_the_newest_value_only() {
    let rounds = vec![text_round("one"), text_round("two"), text_round("three")];
    let mut harness = harness(rounds).await;
    let (handle, _exit) = harness.start().await;
    let mut slow = subscribe(&handle, 0, None, DeltaMode::Off).await;
    let mut fast = subscribe(&handle, 0, None, DeltaMode::Off).await;
    run(&harness, &handle, "a").await;
    run(&harness, &handle, "b").await;
    let last = run(&harness, &handle, "c").await;
    let latest = usage_where(&mut fast, |usage| {
        usage.leaf == Some(last) && usage.usage.used.basis != TokenBasis::Estimated
    })
    .await;
    let settled = async {
        let mut latest = latest;
        while let Ok(newer) =
            timeout(Duration::from_millis(200), usage_where(&mut fast, |_| true)).await
        {
            latest = newer;
        }
        latest
    };
    let latest = settled.await;
    assert_eq!(usage_where(&mut slow, |_| true).await, latest);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_value_can_be_asked_for_and_needs_a_profile() {
    let mut harness = harness(vec![text_round("one")]).await;
    let (handle, _exit) = harness.start().await;
    let one = handle.context_usage().await.expect("measured");
    assert_eq!(one.expect("a profile").leaf, None);
    harness.crash().await;
    let stopped = handle.context_usage().await.expect_err("stopped");
    assert_eq!(stopped.kind(), ErrorKind::Unavailable);

    harness.models.no_profile.store(true, Ordering::SeqCst);
    let (handle, _exit) = harness.start().await;
    assert_eq!(handle.context_usage().await.expect("measured"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_measurement_that_hangs_holds_up_neither_the_actor_nor_its_close() {
    let mut harness = harness(vec![text_round("one")]).await;
    let (handle, exit) = harness.start().await;
    let closed = harness.models.gate.acquire().await.expect("gate");
    let mut watcher = subscribe(&handle, 0, None, DeltaMode::Off).await;
    while !matches!(next(&mut watcher).await, SubscriptionItem::Status(_)) {}
    while harness.models.resolved.load(Ordering::SeqCst) == 0 {
        sleep(Duration::from_millis(5)).await;
    }
    let answered = timeout(Duration::from_secs(1), handle.open_script()).await;
    answered.expect("the actor is free").expect("alive");
    let shut = timeout(Duration::from_secs(1), handle.shutdown()).await;
    shut.expect("closed at once").expect("closed");
    assert_eq!(exit.await.expect("an exit"), Ok(()));
    loop {
        match next(&mut watcher).await {
            SubscriptionItem::Usage(_) => panic!("nothing was measured"),
            SubscriptionItem::Ended { .. } => break,
            _ => {}
        }
    }
    drop(closed);
}
