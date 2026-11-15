//! The queue feed: cursor, snapshot below the floor, live changes, end on shutdown.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::{QUEUE_CHANGE_RETENTION, re_exports::ItemId};
use tokio::time::timeout;
use work_queue::{Delivery, EditCommand, ItemState, Lane};

use super::{
    edits::{blocked, edit},
    fixtures::{Harness, WAIT, config, enqueue, hanging_round, text_round},
    turn::timeout_shutdown,
};
use crate::{
    EndReason, ErrorKind, MAX_INCLUDE_TERMINAL, QueueFeedItem, QueueSubscribeRequest,
    QueueSubscription, SessionHandle,
};

async fn feed(handle: &SessionHandle, from: Option<u64>) -> QueueSubscription {
    timeout(
        WAIT,
        handle.subscribe_queue(QueueSubscribeRequest {
            from,
            include_terminal: 8,
        }),
    )
    .await
    .expect("subscribe in time")
    .expect("subscribe")
}

async fn next(feed: &mut QueueSubscription) -> QueueFeedItem {
    timeout(WAIT, feed.next())
        .await
        .expect("item in time")
        .expect("feed read")
        .expect("feed open")
}

/// Reads live changes until `item` reaches a terminal state.
async fn until_terminal(feed: &mut QueueSubscription, item: ItemId) {
    loop {
        if let QueueFeedItem::Changes(changes) = next(feed).await
            && changes
                .iter()
                .any(|change| change.item.id() == item && change.item.state().is_terminal())
        {
            return;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_from_a_cursor_sends_changes_then_live_then_live_changes() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let first = enqueue(&handle, "first").await;
    harness.wait_item(first, ItemState::is_terminal).await;
    let mut from_start = feed(&handle, Some(0)).await;
    let QueueFeedItem::Changes(changes) = next(&mut from_start).await else {
        panic!("changes first");
    };
    let [change] = &changes[..] else {
        panic!("coalesced to the current row: {changes:?}");
    };
    assert_eq!(change.item.state(), &ItemState::Succeeded);
    let head = from_start.head_change_seq();
    assert_eq!(
        next(&mut from_start).await,
        QueueFeedItem::Live { change_seq: head }
    );

    let mut at_head = feed(&handle, Some(head)).await;
    assert_eq!(
        next(&mut at_head).await,
        QueueFeedItem::Live { change_seq: head }
    );
    let second = enqueue(&handle, "second").await;
    until_terminal(&mut at_head, second).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_without_a_cursor_starts_with_a_snapshot_and_a_cursor_past_the_head_is_refused() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "one").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let mut fresh = feed(&handle, None).await;
    let QueueFeedItem::Snapshot { change_seq, items } = next(&mut fresh).await else {
        panic!("snapshot first");
    };
    assert_eq!(change_seq, fresh.head_change_seq());
    assert!(items.iter().any(|row| row.id() == item));
    assert_eq!(next(&mut fresh).await, QueueFeedItem::Live { change_seq });

    let error = handle
        .subscribe_queue(QueueSubscribeRequest {
            from: Some(change_seq + 1),
            include_terminal: 0,
        })
        .await
        .expect_err("past the head");
    assert_eq!(error.kind(), ErrorKind::CursorMismatch);
    let error = handle
        .subscribe_queue(QueueSubscribeRequest {
            from: None,
            include_terminal: MAX_INCLUDE_TERMINAL + 1,
        })
        .await
        .expect_err("too many");
    assert!(matches!(error.kind(), ErrorKind::InvalidRequest { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_cursor_below_the_change_floor_gets_a_snapshot() {
    let mut harness = Harness::new(
        vec![hanging_round(&["held"]), text_round("reply")],
        config(|_| {}),
    )
    .await;
    let (handle, _running, items) = blocked(&mut harness, ["queued"]).await;
    let stale = feed(&handle, None).await.head_change_seq();
    let mut revision = harness.item(items[0]).await.revision();
    // Each toggle is one feed entry; enough of them prune the cursor's entries.
    for round in 0..=QUEUE_CHANGE_RETENTION {
        let delivery = if round % 2 == 0 {
            Delivery::Steer
        } else {
            Delivery::NextTurn
        };
        revision = edit(
            &handle,
            EditCommand::SetOptions {
                item: items[0],
                expected: revision,
                delivery: Some(delivery),
                overrides: None,
            },
        )
        .await
        .item
        .revision();
    }
    let mut lagging = feed(&handle, Some(stale)).await;
    let QueueFeedItem::Snapshot { items: rows, .. } = next(&mut lagging).await else {
        panic!("snapshot for a cursor below the floor");
    };
    assert!(rows.iter().any(|row| row.id() == items[0]));
    assert!(matches!(
        next(&mut lagging).await,
        QueueFeedItem::Live { .. }
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_ends_when_the_actor_closes_and_list_queue_reads_one_snapshot() {
    let mut harness = Harness::new(vec![text_round("reply")], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "one").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let listed = timeout(WAIT, handle.list_queue(4))
        .await
        .expect("in time")
        .expect("list");
    assert!(listed.items.iter().any(|row| row.id() == item));
    assert!(matches!(
        handle.list_queue(MAX_INCLUDE_TERMINAL + 1).await.map(drop),
        Err(error) if matches!(error.kind(), ErrorKind::InvalidRequest { .. })
    ));
    let mut live = feed(&handle, None).await;
    assert!(matches!(
        next(&mut live).await,
        QueueFeedItem::Snapshot { .. }
    ));
    assert!(matches!(next(&mut live).await, QueueFeedItem::Live { .. }));
    timeout_shutdown(&handle).await;
    assert_eq!(
        next(&mut live).await,
        QueueFeedItem::Ended {
            reason: EndReason::Shutdown
        }
    );
    assert!(
        timeout(WAIT, live.next())
            .await
            .expect("in time")
            .expect("ok")
            .is_none()
    );
}
