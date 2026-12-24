//! Replay then live, lag reset with gapless resume, late joiners, delta gaps.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use session::SessionEvent;
use tokio::time::sleep;
use work_queue::{ItemState, StopScope};

use super::fixtures::{
    Harness, config, decode, device, enqueue, events, finished, hanging_round, idempotency_key,
    next, subscribe, text_round, wait_delta_text, wait_events,
};
use crate::{
    DeltaMode, ErrorKind, EventCursor, ResetReason, StopRequest, SubscribeRequest, SubscriptionItem,
};

fn seqs(item: &SubscriptionItem) -> Vec<u64> {
    match item {
        SubscriptionItem::Events(records) => records
            .iter()
            .map(|record| record.record().seq().get())
            .collect(),
        _ => Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn subscription_replays_history_then_delivers_live_events() {
    let mut harness = Harness::new(vec![text_round("one")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let first = enqueue(&handle, "first").await;
    harness.wait_item(first, ItemState::is_terminal).await;
    let mut subscription = subscribe(&handle, 0, None, DeltaMode::Off).await;
    let head = subscription.head_seq();
    let mut seen = Vec::new();
    loop {
        let item = next(&mut subscription).await;
        if let SubscriptionItem::Live { next } = item {
            assert_eq!(next, head + 1);
            break;
        }
        seen.extend(seqs(&item));
    }
    assert_eq!(seen, (1..=head).collect::<Vec<_>>());
    assert!(matches!(
        next(&mut subscription).await,
        SubscriptionItem::Status(_)
    ));
    enqueue(&handle, "second").await;
    let mut finished_count = 0;
    while finished_count == 0 {
        let item = next(&mut subscription).await;
        for seq in seqs(&item) {
            seen.push(seq);
        }
        finished_count += finished(&decode(&item)).len();
    }
    let expected: Vec<u64> = (1..=*seen.last().expect("events")).collect();
    assert_eq!(seen, expected, "live events are contiguous after replay");
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_subscriber_is_reset_then_resumes_without_a_gap() {
    let config = config(|parts| parts.notifier_capacity = 2);
    let mut harness = Harness::new(vec![text_round("one")], config).await;
    let (handle, _exit) = harness.start().await;
    let mut slow = subscribe(&handle, 0, None, DeltaMode::Off).await;
    let item = enqueue(&handle, "first").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let mut cursor = (0, None);
    let reset = loop {
        match next(&mut slow).await {
            SubscriptionItem::Events(records) => {
                let last = records.last().expect("non-empty page");
                cursor = (last.record().seq().get(), Some(last.hash()));
            }
            SubscriptionItem::Reset {
                reason,
                resume_from,
            } => break (reason, resume_from),
            _ => {}
        }
    };
    assert_eq!(reset, (ResetReason::Lagged, cursor.0));
    assert!(
        timeout_none(&mut slow).await,
        "a reset subscription is over"
    );
    let mut resumed = subscribe(&handle, cursor.0, cursor.1, DeltaMode::Off).await;
    let head = resumed.head_seq();
    let mut seen = Vec::new();
    loop {
        let item = next(&mut resumed).await;
        if matches!(item, SubscriptionItem::Live { .. }) {
            break;
        }
        seen.extend(seqs(&item));
    }
    assert_eq!(seen, ((cursor.0 + 1)..=head).collect::<Vec<_>>());
}

async fn timeout_none(subscription: &mut crate::Subscription) -> bool {
    matches!(
        tokio::time::timeout(super::fixtures::WAIT, subscription.next()).await,
        Ok(Ok(None))
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn subscribe_rejects_a_cursor_past_the_head_or_with_a_wrong_hash() {
    let mut harness = Harness::new(vec![text_round("one")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let head = handle.status().current().head_seq.get();
    for (after_seq, after_hash) in [
        (head + 1, None),
        (1, Some(session::re_exports::EventHash::from_bytes([9; 32]))),
    ] {
        let request = SubscribeRequest {
            from: EventCursor {
                after_seq,
                after_hash,
            },
            deltas: DeltaMode::Off,
        };
        let error = handle.subscribe(request).await.expect_err("mismatch");
        assert_eq!(error.kind(), ErrorKind::CursorMismatch);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn late_joiner_gets_the_open_block_snapshot_then_newer_deltas() {
    let mut harness = Harness::new(vec![hanging_round(&["hello ", "world"])], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let mut early = subscribe(&handle, 0, None, DeltaMode::On).await;
    enqueue(&handle, "go").await;
    wait_delta_text(&mut early, "hello world").await;
    let mut late = subscribe(&handle, 0, None, DeltaMode::On).await;
    let mut block_started = false;
    let snapshot = loop {
        let item = next(&mut late).await;
        block_started |= decode(&item)
            .iter()
            .any(|event| matches!(event, SessionEvent::BlockStarted(_)));
        if let SubscriptionItem::BlockSnapshot(snapshot) = item {
            break snapshot;
        }
    };
    assert!(
        block_started,
        "the snapshot follows the replayed BlockStarted"
    );
    assert_eq!(snapshot.text, "hello world");
    assert_eq!(snapshot.upto_delta_seq, 2);
    assert_eq!(snapshot.omitted_prefix_bytes, 0);
    stop_running(&handle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lagging_delta_subscriber_gets_a_gap_then_a_snapshot() {
    let parts: Vec<String> = (0..10).map(|index| format!("{index}")).collect();
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    let config = config(|parts| parts.delta_capacity = 2);
    let mut harness = Harness::new(vec![hanging_round(&refs)], config).await;
    let (handle, _exit) = harness.start().await;
    let mut lagging = subscribe(&handle, 0, None, DeltaMode::On).await;
    let mut watcher = subscribe(&handle, 0, None, DeltaMode::On).await;
    enqueue(&handle, "go").await;
    wait_events(&handle, |events| {
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::BlockStarted(_)))
    })
    .await;
    // The watcher drains promptly; give the stream time to finish its deltas.
    let _elapsed = tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            let _item = next(&mut watcher).await;
        }
    })
    .await;
    let mut gap = None;
    let snapshot = loop {
        match next(&mut lagging).await {
            SubscriptionItem::DeltaGap {
                target: crate::DeltaTarget::Block(block_id),
            } => gap = Some(block_id),
            SubscriptionItem::BlockSnapshot(snapshot) if gap.is_some() => break snapshot,
            _ => {}
        }
    };
    assert_eq!(Some(snapshot.block_id), gap);
    assert_eq!(snapshot.text, "0123456789");
    assert_eq!(snapshot.upto_delta_seq, 10);
    stop_running(&handle).await;
}

async fn stop_running(handle: &crate::SessionHandle) {
    let request = StopRequest {
        scope: StopScope::RunningTurn,
        by: device(),
        key: idempotency_key(),
    };
    tokio::time::timeout(super::fixtures::WAIT, handle.stop(request))
        .await
        .expect("stop in time")
        .expect("stop");
}

/// A subscriber whose commit notices are late: the live message alone finds the head.
#[tokio::test(flavor = "multi_thread")]
async fn a_delta_ahead_of_its_start_replays_one_page_per_step_up_to_the_head() {
    let mut harness = Harness::new(vec![hanging_round(&["hello"])], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "go").await;
    let mut watcher = subscribe(&handle, 0, None, DeltaMode::On).await;
    let mut block = None;
    while block.is_none() {
        block = decode(&next(&mut watcher).await)
            .iter()
            .find_map(|event| match event {
                SessionEvent::BlockStarted(started) => Some((started.block_id, started.turn_id)),
                _ => None,
            });
    }
    let (block, turn) = block.expect("block started");
    let head = handle.status().current().head_seq.get();

    let (_silent, notices) = tokio::sync::broadcast::channel(4);
    let live = Arc::new(crate::live::Live::new(16));
    let (snapshot, receiver) = live.subscribe();
    let mut late = crate::Subscription::new(crate::subscription::Attach {
        db: Arc::from(harness.reader().await),
        store_deadline: super::fixtures::WAIT,
        page_bytes: 1,
        head_seq: 1,
        head_hash: None,
        after_seq: 1,
        notices,
        status: handle.status(),
        usage: tokio::sync::watch::channel(None).1,
        live: Some((Arc::clone(&live), snapshot, receiver)),
    });
    assert!(matches!(
        next(&mut late).await,
        SubscriptionItem::Live { next: 2 }
    ));
    assert!(matches!(next(&mut late).await, SubscriptionItem::Status(_)));
    // A block nothing committed is dropped after the replay; the open one is delivered.
    let unknown = session::re_exports::BlockId::from_bytes([9; 16]);
    for block in [unknown, block] {
        live.open(block, turn, event_records::BlockKind::Text);
        live.delta(block, "tail");
    }
    let mut seen = Vec::new();
    let delta = loop {
        match next(&mut late).await {
            item @ SubscriptionItem::Events(_) => {
                seen.extend(seqs(&item));
                assert_eq!(seqs(&item).len(), 1, "one bounded page per step");
                assert_eq!(late.is_behind(), seen.last() != Some(&head));
            }
            SubscriptionItem::Status(_) => {}
            other => break other,
        }
    };
    assert_eq!(seen, (2..=head).collect::<Vec<_>>());
    assert!(matches!(
        delta,
        SubscriptionItem::BlockDelta { block_id, delta_seq: 1, .. } if block_id == block
    ));
    stop_running(&handle).await;
}
