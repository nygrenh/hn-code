//! A crash at every commit boundary recovers to one closed state.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::Effect;
use serde_json::json;
use session::{SessionEvent, re_exports::ItemId};
use tokio::time::timeout;
use work_queue::ItemState;

use super::super::fixtures::{
    Act, Fault, Harness, Rule, Target, WAIT, config, enqueue, events, script_round, text_round,
};
use super::{allow_writes, children, parents, requested, tool};

/// Runs the script until commit `nth`, crashes there, and returns whether it was reached.
async fn crash_at(nth: usize, fault: Fault) -> bool {
    let code = json!({"put": 1, "calls": [["read", "{}"], ["write", "{}"], ["read", "{}"]]});
    let scripts = vec![script_round("mixed", code), text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![
        tool("read", Effect::ReadWorkspace, Act::Reply),
        tool("write", Effect::WriteWorkspace, Act::Reply),
    ]);
    let (handle, _exit) = harness.start().await;
    allow_writes(&harness, &handle).await;
    let item = enqueue(&handle, "mixed").await;
    let hit_before_run = Rule::new(Target::Nth(nth), fault);
    harness.store.arm(Arc::clone(&hit_before_run));
    let reached = tokio::select! {
        hit = timeout(WAIT, hit_before_run.hit.notified()) => hit.map(|()| true).expect("in time"),
        _row = harness.wait_item(item, ItemState::is_terminal) => false,
    };
    harness.crash().await;
    if reached {
        assert_closed(&mut harness, item, nth).await;
    }
    reached
}

async fn assert_closed(harness: &mut Harness, item: ItemId, nth: usize) {
    let mut before = None;
    for _ in 0..2 {
        let (handle, _exit) = harness.start().await;
        // A turn cut before its claim runs now; a claimed one is interrupted.
        harness.wait_item(item, ItemState::is_terminal).await;
        let snapshot = harness.reader().await.load().await.expect("load");
        assert!(snapshot.running.is_none(), "commit {nth}");
        assert!(snapshot.attempts.is_empty(), "commit {nth}");
        let events = events(&handle).await;
        assert_eq!(
            children(&events).len(),
            requested(&events).len(),
            "commit {nth}"
        );
        for parent in parents(&events) {
            let digest = parent.child_digest.as_ref().expect("digest");
            assert_eq!(digest.total as usize, requested(&events).len());
        }
        let ends = events
            .iter()
            .filter(|event| matches!(event, SessionEvent::TurnFinished(_)))
            .count();
        assert_eq!(ends, 1, "commit {nth}");
        if let Some(before) = before.replace(events.len()) {
            assert_eq!(before, events.len(), "a second open changes nothing");
        }
        drop(handle);
        harness.crash().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_before_or_after_any_commit_of_a_script_turn_closes_it_once() {
    for fault in [Fault::HangBefore, Fault::HangAfter] {
        let mut nth = 0;
        while Box::pin(crash_at(nth, fault.clone())).await {
            nth += 1;
        }
        assert!(nth >= 10, "only {nth} commits were cut");
    }
}
