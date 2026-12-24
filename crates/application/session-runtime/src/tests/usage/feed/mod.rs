//! The feed alone: how often it measures, and that the newest target wins.
use crate::prelude::*;

use std::sync::{Arc, atomic::Ordering};

use runtime_base::CancellationToken;
use session::re_exports::EventSeq;
use tokio::time::{Duration, Instant, sleep, timeout};

use super::{
    super::fixtures::{Harness, WAIT},
    harness,
};
use crate::{
    ContextMeter, ContextMeterParts,
    context_usage::{TargetModel, UsageFeed, UsageTarget},
};

const INTERVAL: Duration = Duration::from_millis(50);

async fn feed(harness: &Harness) -> UsageFeed {
    let ports = harness.ports();
    let meter = ContextMeter::new(ContextMeterParts {
        db: Arc::from(harness.reader().await),
        models: ports.models,
        blobs: ports.blobs,
        tools: ports.tools,
        folder: harness.folder(),
        deadline: WAIT,
    });
    UsageFeed::new(meter, INTERVAL, &CancellationToken::new())
}

fn target(seq: u64) -> UsageTarget {
    UsageTarget {
        head_seq: EventSeq::new(seq).expect("not zero"),
        leaf: None,
        model: TargetModel::Profile(Some(super::ProfileId::from_bytes([4; 16]))),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn values_keep_their_distance_and_the_last_one_arrives() {
    let harness = harness(Vec::new()).await;
    let mut feed = feed(&harness).await;
    let mut values = feed.watch();
    let started = Instant::now();
    let mut seen = Vec::new();
    let mut last = 0;
    while started.elapsed() < INTERVAL * 6 {
        last += 1;
        feed.request(target(last)).expect("asked");
        sleep(Duration::from_millis(2)).await;
    }
    let requests = async {
        while seen.last() != Some(&last) {
            values.changed().await.expect("a value");
            let value = values.borrow_and_update().clone();
            seen.push(value.expect("measured").head_seq.get());
        }
    };
    timeout(WAIT, requests)
        .await
        .expect("the last target is measured");
    let measured = harness.models.resolved.load(Ordering::SeqCst) as u128;
    let most = started.elapsed().as_millis() / INTERVAL.as_millis() + 1;
    assert!(measured <= most, "{measured} values for {last} requests");
    feed.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn targets_that_come_during_a_measurement_are_one() {
    let harness = harness(Vec::new()).await;
    let mut feed = feed(&harness).await;
    let mut values = feed.watch();
    let gate = harness.models.gate.acquire().await.expect("gate");
    feed.request(target(1)).expect("asked");
    while harness.models.resolved.load(Ordering::SeqCst) == 0 {
        sleep(Duration::from_millis(1)).await;
    }
    for seq in 2..=9 {
        feed.request(target(seq)).expect("asked");
    }
    drop(gate);
    let wanted = |value: &Option<crate::ContextUsageView>| {
        value
            .as_ref()
            .is_some_and(|value| value.head_seq.get() == 9)
    };
    let newest = timeout(WAIT, values.wait_for(wanted)).await;
    newest.expect("in time").expect("a value");
    assert_eq!(harness.models.resolved.load(Ordering::SeqCst), 2);

    // Nobody watches, so nothing runs; the next watcher does not see the old value.
    drop(values);
    feed.request(target(10)).expect("ignored");
    assert_eq!(feed.watch().borrow().clone(), None);
    sleep(INTERVAL * 2).await;
    assert_eq!(harness.models.resolved.load(Ordering::SeqCst), 2);
    feed.shutdown().await;
    let _late = feed.watch();
    feed.request(target(11)).expect("a stopped feed ignores it");
}
