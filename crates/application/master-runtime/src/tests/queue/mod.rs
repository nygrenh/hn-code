//! Queue pass-throughs: edits, retry, reads and the queue feed, through session activation.
use crate::prelude::*;

use id_base::{ItemId, SessionId};
use session_runtime::{EditRequest, QueueFeedItem, QueueSubscribeRequest, RetryRequest};
use tokio::time::timeout;
use work_queue::{EditCommand, ItemRevision, ItemState, MoveTo, RetryCommand, StopScope};

use super::fixtures::{
    Env, WAIT, add_profile, create, enqueue, hanging_round, key, register, shutdown, text_round,
};
use crate::{ErrorKind, MasterRuntime, SessionQueueFeed};

async fn next(feed: &mut SessionQueueFeed) -> QueueFeedItem {
    timeout(WAIT, feed.next())
        .await
        .expect("item in time")
        .expect("feed read")
        .expect("feed open")
}

async fn session(runtime: &MasterRuntime, env: &Env) -> SessionId {
    let project = register(runtime, env).await;
    let profile = add_profile(runtime, "fake", None).await;
    create(runtime, &project, Some(profile.parts().profile_id))
        .await
        .parts()
        .session_id
}

fn queue_kind(error: &crate::Error) -> work_queue::ErrorKind {
    match error.kind() {
        ErrorKind::Session {
            kind: session_runtime::ErrorKind::Queue { kind },
        } => kind,
        other => panic!("not a queue error: {other:?}"),
    }
}

/// A hanging turn holds the lane, so `queued` stays queued behind it.
async fn held(env: &Env, runtime: &MasterRuntime) -> (SessionId, ItemId, ItemId) {
    let session_id = session(runtime, env).await;
    let running = enqueue(runtime, session_id, "hold").await;
    super::fixtures::wait_for("the running turn", || async {
        (env.item(session_id, running).await.state() == &ItemState::Running).then_some(())
    })
    .await;
    let queued = enqueue(runtime, session_id, "waiting").await;
    (session_id, running, queued)
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_edits_route_to_the_actor_and_a_stale_revision_names_the_current_one() {
    let env = Env::new(vec![hanging_round(), text_round("done")]);
    let runtime = env.start().await;
    let (session_id, _running, queued) = held(&env, &runtime).await;
    let edit = |expected: u32| EditRequest {
        command: EditCommand::Move {
            item: queued,
            expected: ItemRevision::new(expected).expect("revision"),
            to: MoveTo::Head,
        },
        by: work_queue::Actor::Master,
        key: key(),
        uploads: Vec::new(),
    };
    let edited = timeout(WAIT, runtime.edit_item(session_id, edit(1)))
        .await
        .expect("in time")
        .expect("edited");
    assert_eq!(edited.item.revision().get(), 2);
    let stale = timeout(WAIT, runtime.edit_item(session_id, edit(1)))
        .await
        .expect("in time")
        .expect_err("stale");
    assert!(matches!(
        queue_kind(&stale),
        work_queue::ErrorKind::StaleRevision { current, .. } if current.get() == 2
    ));
    let read = timeout(WAIT, runtime.work_item(session_id, queued))
        .await
        .expect("in time")
        .expect("read");
    assert_eq!(read.revision().get(), 2);
    let listed = timeout(WAIT, runtime.list_queue(session_id, 0))
        .await
        .expect("in time")
        .expect("listed");
    assert!(listed.items.iter().any(|item| item.id() == queued));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_of_a_stopped_turn_queues_a_linked_item_and_live_or_cancelled_ones_are_refused() {
    let env = Env::new(vec![hanging_round(), text_round("done")]);
    let runtime = env.start().await;
    let (session_id, running, queued) = held(&env, &runtime).await;
    let retry = |item| RetryRequest {
        command: RetryCommand {
            item,
            overrides: None,
        },
        by: work_queue::Actor::Master,
        key: key(),
    };
    let refused = timeout(WAIT, runtime.retry(session_id, retry(queued)))
        .await
        .expect("in time")
        .expect_err("queued items are not retryable");
    assert!(matches!(
        queue_kind(&refused),
        work_queue::ErrorKind::NotRetryable { .. }
    ));
    let cancel = EditRequest {
        command: EditCommand::Cancel {
            item: queued,
            expected: None,
        },
        by: work_queue::Actor::Master,
        key: key(),
        uploads: Vec::new(),
    };
    timeout(WAIT, runtime.edit_item(session_id, cancel))
        .await
        .expect("in time")
        .expect("cancelled");
    let refused = timeout(WAIT, runtime.retry(session_id, retry(queued)))
        .await
        .expect("in time")
        .expect_err("cancelled items are not retryable");
    assert!(matches!(
        queue_kind(&refused),
        work_queue::ErrorKind::NotRetryable { .. }
    ));
    let stop = session_runtime::StopRequest {
        scope: StopScope::RunningTurn,
        by: work_queue::Actor::Master,
        key: key(),
    };
    timeout(WAIT, runtime.stop(session_id, stop))
        .await
        .expect("in time")
        .expect("stopped");
    super::fixtures::wait_for("the stopped turn", || async {
        env.item(session_id, running)
            .await
            .state()
            .is_terminal()
            .then_some(())
    })
    .await;
    let retried = timeout(WAIT, runtime.retry(session_id, retry(running)))
        .await
        .expect("in time")
        .expect("retried");
    assert_eq!(retried.item.retry_of(), Some(running));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_queue_feed_snapshots_goes_live_and_follows_changes() {
    let env = Env::new(vec![hanging_round(), text_round("done")]);
    let runtime = env.start().await;
    let (session_id, running, queued) = held(&env, &runtime).await;
    let mut feed = timeout(
        WAIT,
        runtime.subscribe_queue(
            session_id,
            QueueSubscribeRequest {
                from: None,
                include_terminal: 0,
            },
        ),
    )
    .await
    .expect("in time")
    .expect("subscribed");
    let head = feed.head_change_seq();
    let QueueFeedItem::Snapshot { change_seq, items } = next(&mut feed).await else {
        panic!("a snapshot first");
    };
    assert_eq!(change_seq, head);
    let ids: Vec<ItemId> = items.iter().map(work_queue::WorkItem::id).collect();
    assert!(ids.contains(&running) && ids.contains(&queued));
    assert_eq!(
        next(&mut feed).await,
        QueueFeedItem::Live { change_seq: head }
    );
    let stop = session_runtime::StopRequest {
        scope: StopScope::Item(queued),
        by: work_queue::Actor::Master,
        key: key(),
    };
    timeout(WAIT, runtime.stop(session_id, stop))
        .await
        .expect("in time")
        .expect("stopped");
    let QueueFeedItem::Changes(changes) = next(&mut feed).await else {
        panic!("live changes");
    };
    assert!(changes.iter().all(|change| change.change_seq > head));
    assert!(changes.iter().any(|change| change.item.id() == queued));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_calls_on_an_unknown_session_are_not_found() {
    let env = Env::new(vec![text_round("done")]);
    let runtime = env.start().await;
    let unknown = SessionId::from_bytes([9; 16]);
    let error = timeout(WAIT, runtime.list_queue(unknown, 0))
        .await
        .expect("in time")
        .expect_err("unknown");
    assert!(matches!(error.kind(), ErrorKind::Catalog { .. }));
    let error = timeout(
        WAIT,
        runtime.subscribe_queue(
            unknown,
            QueueSubscribeRequest {
                from: Some(1),
                include_terminal: 0,
            },
        ),
    )
    .await
    .expect("in time")
    .expect_err("unknown");
    assert!(matches!(error.kind(), ErrorKind::Catalog { .. }));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queue_cursor_past_the_head_is_a_cursor_mismatch() {
    let env = Env::new(vec![text_round("done")]);
    let runtime = env.start().await;
    let session_id = session(&runtime, &env).await;
    let error = timeout(
        WAIT,
        runtime.subscribe_queue(
            session_id,
            QueueSubscribeRequest {
                from: Some(1_000),
                include_terminal: 0,
            },
        ),
    )
    .await
    .expect("in time")
    .expect_err("past the head");
    assert_eq!(
        error.kind(),
        ErrorKind::Session {
            kind: session_runtime::ErrorKind::CursorMismatch
        }
    );
    shutdown(runtime).await;
}
