//! A crash at every commit of a turn that summarises leaves a root, a closed run or neither.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use super::{
    super::{
        fixtures::{Fault, Rule, Target},
        plans::crash::reached,
    },
    *,
};

/// Crashes at commit `nth` counted from the message; returns whether it was reached.
async fn crash_at(nth: usize, fault: Fault, overflow: bool) -> bool {
    let mut after = vec![text_round(SUMMARY), text_round("done")];
    if overflow {
        after.insert(0, refused());
    }
    let (mut harness, handle, _exit, _) = filled(Vec::new()).await;
    if overflow {
        unlimited(&harness);
    }
    for round in after {
        harness.provider.push(round);
    }
    let rule = Rule::new(Target::Nth(nth), fault.clone());
    harness.store.arm(Arc::clone(&rule));
    let work = async {
        let item = enqueue(&handle, "and now?").await;
        harness.wait_item(item, ItemState::is_terminal).await;
    };
    let hit = reached(&rule, work).await;
    harness.crash().await;
    harness.store.arm(Rule::new(Target::Nth(usize::MAX), fault));
    harness.provider.clear();
    // A summary answers every request, whether it asks for one or not.
    harness.provider.push(text_round(SUMMARY));
    let (handle, _exit) = harness.start().await;
    for item in handle.list_queue(64).await.expect("list").items {
        ended(&harness, item.id()).await;
    }
    let all = events(&handle).await;
    assert_eq!(starts(&all), roots(&all).len() + failures(&all).len());
    for failure in failures(&all) {
        assert_eq!(failure.failure, SummaryFailure::Interrupted, "commit {nth}");
    }
    run(&harness, &handle, "go on").await;
    let all = events(&handle).await;
    assert_eq!(starts(&all), roots(&all).len() + failures(&all).len());
    assert!(harness.resources.all_released());
    hit
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_at_every_commit_closes_the_run_and_the_conversation_goes_on() {
    for overflow in [false, true] {
        for fault in [Fault::HangBefore, Fault::HangAfter] {
            for nth in 0.. {
                if !Box::pin(crash_at(nth, fault.clone(), overflow)).await {
                    break;
                }
            }
        }
    }
}
