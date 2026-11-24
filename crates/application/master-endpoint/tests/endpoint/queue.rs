//! Queue RPCs and the queue feed: edits with revision preconditions, retry, reads, and
//! `SubscribeQueue` replay → `Live` → live changes.

use std::time::{Duration, Instant};

use id_base::{ItemId, SessionId};
use protocol::{
    CancelQueueItem, ClientBody, Delivery, EnqueueRetry, ErrorCode, ErrorDetail, GetWorkItem,
    ItemState, ListQueue, MessageContent, MoveQueueItem, MoveTo, NotFoundEntity, Page,
    PreconditionCurrent, QueueChange, QueueCursor, ReplaceQueueItem, ServerBody,
    SetQueueItemOptions, Stop, StopScope, SubHead, SubId, SubscribeQueue, SubscriptionErrorReason,
    WireCodec, WorkItemPayload, WorkItemSummary,
};

use crate::{
    client::{Client, error},
    fixture::{Master, Step, bounded, start_block, text},
    key, session, turn,
};

pub(crate) async fn enqueue(client: &mut Client, session: SessionId, markdown: &str) -> ItemId {
    match client.request(turn(session, markdown)).await {
        ServerBody::Enqueued(enqueued) => enqueued.item.item_id,
        other => panic!("not enqueued: {other:?}"),
    }
}

async fn list(
    client: &mut Client,
    session: SessionId,
    include_terminal: u16,
) -> Vec<WorkItemSummary> {
    match client
        .request(ClientBody::ListQueue(ListQueue {
            session_id: session,
            include_terminal,
        }))
        .await
    {
        ServerBody::QueuePage(page) => {
            assert_eq!(page.page, Page::Last);
            page.items
        }
        other => panic!("not listed: {other:?}"),
    }
}

async fn wait_state(client: &mut Client, session: SessionId, item: ItemId, state: ItemState) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let items = list(client, session, 16).await;
        if items
            .iter()
            .any(|row| row.item_id == item && row.state.state == state)
        {
            return;
        }
        assert!(Instant::now() < until, "{item:?} never reached {state:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A session whose turn lane is held by a hanging turn, with `a` and `b` queued behind it.
pub(crate) async fn held(
    master: &Master,
    client: &mut Client,
) -> (SessionId, ItemId, ItemId, ItemId) {
    master
        .factory
        .provider
        .push(vec![start_block(), text("held"), Step::Hang]);
    let session = session(master, client).await;
    let running = enqueue(client, session, "hold").await;
    wait_state(client, session, running, ItemState::RUNNING).await;
    let a = enqueue(client, session, "a").await;
    let b = enqueue(client, session, "b").await;
    (session, running, a, b)
}

pub(crate) fn move_item(
    session: SessionId,
    item: ItemId,
    revision: u32,
    to: MoveTo,
) -> MoveQueueItem {
    MoveQueueItem {
        session_id: session,
        idempotency_key: key(),
        item_id: item,
        expected_revision: revision,
        to,
    }
}

fn edited(body: ServerBody) -> WorkItemSummary {
    match body {
        ServerBody::QueueItemEdited(edited) => {
            assert!(edited.queue_change_seq > 0 || edited.replayed == protocol::Replayed::Yes);
            edited.item
        }
        other => panic!("not edited: {other:?}"),
    }
}

fn precondition(body: ServerBody) -> PreconditionCurrent {
    let refused = error(body);
    assert_eq!(refused.code, ErrorCode::PRECONDITION_FAILED);
    match refused.detail().unwrap() {
        Some(ErrorDetail::PreconditionFailed { current }) => {
            PreconditionCurrent::from_open(&current).unwrap().unwrap()
        }
        other => panic!("expected a precondition, got {other:?}"),
    }
}

fn not_found(body: ServerBody) -> NotFoundEntity {
    match error(body).detail().unwrap() {
        Some(ErrorDetail::NotFound { entity }) => entity,
        other => panic!("expected not found, got {other:?}"),
    }
}

fn state_of(current: &PreconditionCurrent) -> ItemState {
    match current {
        PreconditionCurrent::ItemState(state) => state.state,
        other => panic!("expected an item state, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn move_reorders_a_lane_replays_its_key_and_a_stale_revision_names_the_current_one() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let (session, _running, a, b) = held(&master, &mut client).await;
        let request = move_item(session, b, 1, MoveTo::Before(a));
        let moved = edited(client.request(ClientBody::MoveQueueItem(request)).await);
        assert_eq!(moved.revision, 2);
        let replay = client.request(ClientBody::MoveQueueItem(request)).await;
        let ServerBody::QueueItemEdited(replay) = replay else {
            panic!("not replayed: {replay:?}");
        };
        assert_eq!(replay.replayed, protocol::Replayed::Yes);
        let mut rows: Vec<WorkItemSummary> = list(&mut client, session, 0)
            .await
            .into_iter()
            .filter(|row| row.state.state == ItemState::QUEUED)
            .collect();
        rows.sort_by_key(|row| row.position);
        let order: Vec<ItemId> = rows.iter().map(|row| row.item_id).collect();
        assert_eq!(order, [b, a]);
        let stale = client
            .request(ClientBody::MoveQueueItem(move_item(
                session,
                b,
                1,
                MoveTo::Tail,
            )))
            .await;
        assert_eq!(precondition(stale), PreconditionCurrent::Revision(2));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn move_against_an_anchor_outside_the_lane_or_an_unknown_item_is_refused() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (session, _running, a, _b) = held(&master, &mut client).await;
        let foreign = ItemId::from_bytes([7; 16]);
        let refused = client
            .request(ClientBody::MoveQueueItem(move_item(
                session,
                a,
                1,
                MoveTo::Before(foreign),
            )))
            .await;
        assert_eq!(precondition(refused), PreconditionCurrent::LaneMismatch);
        let unknown = client
            .request(ClientBody::MoveQueueItem(move_item(
                session,
                foreign,
                1,
                MoveTo::Head,
            )))
            .await;
        assert_eq!(not_found(unknown), NotFoundEntity::ITEM);
        let zero = client
            .request(ClientBody::MoveQueueItem(move_item(
                session,
                a,
                0,
                MoveTo::Head,
            )))
            .await;
        assert_eq!(error(zero).code, ErrorCode::INVALID_REQUEST);
        let other_session = client
            .request(ClientBody::MoveQueueItem(move_item(
                SessionId::from_bytes([9; 16]),
                a,
                1,
                MoveTo::Head,
            )))
            .await;
        assert_eq!(not_found(other_session), NotFoundEntity::SESSION);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replace_options_and_cancel_edit_a_queued_item_and_a_cancelled_one_is_not_queued() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let (session, running, a, _b) = held(&master, &mut client).await;
        let replaced = edited(
            client
                .request(ClientBody::ReplaceQueueItem(ReplaceQueueItem {
                    session_id: session,
                    idempotency_key: key(),
                    item_id: a,
                    expected_revision: 1,
                    content: MessageContent::Inline {
                        markdown: String::from("a, edited"),
                    },
                    attachments: Vec::new(),
                }))
                .await,
        );
        assert_eq!(replaced.preview, "a, edited");
        assert_eq!(replaced.revision, 2);
        let steered = edited(
            client
                .request(ClientBody::SetQueueItemOptions(SetQueueItemOptions {
                    session_id: session,
                    idempotency_key: key(),
                    item_id: a,
                    expected_revision: 2,
                    delivery: Some(Delivery::Steer),
                    overrides: None,
                }))
                .await,
        );
        assert_eq!(steered.delivery, Some(Delivery::Steer));
        let cancel = |expected_revision| {
            ClientBody::CancelQueueItem(CancelQueueItem {
                session_id: session,
                idempotency_key: key(),
                item_id: a,
                expected_revision,
            })
        };
        assert_eq!(
            precondition(client.request(cancel(Some(1))).await),
            PreconditionCurrent::Revision(3)
        );
        let cancelled = edited(client.request(cancel(None)).await);
        assert_eq!(cancelled.state.state, ItemState::CANCELLED);
        let late = client
            .request(ClientBody::MoveQueueItem(move_item(
                session,
                a,
                4,
                MoveTo::Head,
            )))
            .await;
        assert_eq!(state_of(&precondition(late)), ItemState::CANCELLED);
        // The running item is not queued either: replacing it is refused by its state.
        let running_replace = client
            .request(ClientBody::ReplaceQueueItem(ReplaceQueueItem {
                session_id: session,
                idempotency_key: key(),
                item_id: running,
                expected_revision: 1,
                content: MessageContent::Inline {
                    markdown: String::from("too late"),
                },
                attachments: Vec::new(),
            }))
            .await;
        assert_eq!(state_of(&precondition(running_replace)), ItemState::RUNNING);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_links_a_stopped_turn_and_refuses_a_queued_item() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (session, running, a, _b) = held(&master, &mut client).await;
        let retry = |item| {
            ClientBody::EnqueueRetry(EnqueueRetry {
                session_id: session,
                idempotency_key: key(),
                item_id: item,
                overrides: None,
            })
        };
        assert_eq!(
            state_of(&precondition(client.request(retry(a)).await)),
            ItemState::QUEUED
        );
        match client
            .request(ClientBody::Stop(Stop {
                session_id: session,
                idempotency_key: key(),
                scope: StopScope::RunningTurn,
            }))
            .await
        {
            ServerBody::StopAccepted(_) => {}
            other => panic!("not stopped: {other:?}"),
        }
        wait_state(&mut client, session, running, ItemState::STOPPED).await;
        let retried = match client.request(retry(running)).await {
            ServerBody::Enqueued(enqueued) => enqueued.item,
            other => panic!("not retried: {other:?}"),
        };
        assert_eq!(retried.retry_of, Some(running));
        assert_eq!(
            not_found(client.request(retry(ItemId::from_bytes([3; 16]))).await),
            NotFoundEntity::ITEM
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn get_work_item_returns_the_typed_payload_and_unknown_items_are_not_found() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let (session, _running, a, _b) = held(&master, &mut client).await;
        let detail = match client
            .request(ClientBody::GetWorkItem(GetWorkItem {
                session_id: session,
                item_id: a,
            }))
            .await
        {
            ServerBody::WorkItemDetail(detail) => detail,
            other => panic!("no detail: {other:?}"),
        };
        assert_eq!(detail.item.item_id, a);
        match WorkItemPayload::from_open(&detail.payload).unwrap() {
            Some(WorkItemPayload::Turn(item)) => assert_eq!(
                item.content,
                MessageContent::Inline {
                    markdown: String::from("a")
                }
            ),
            other => panic!("not a turn payload: {other:?}"),
        }
        let unknown = client
            .request(ClientBody::GetWorkItem(GetWorkItem {
                session_id: session,
                item_id: ItemId::from_bytes([5; 16]),
            }))
            .await;
        assert_eq!(not_found(unknown), NotFoundEntity::ITEM);
        master.stop().await;
    })
    .await;
}

pub(crate) async fn subscribe(
    client: &mut Client,
    sub: SubId,
    session: SessionId,
    from: Option<u64>,
) -> ServerBody {
    let corr = client
        .send(
            ClientBody::SubscribeQueue(SubscribeQueue {
                session_id: session,
                from: from.map(|change_seq| QueueCursor { change_seq }),
                include_terminal: 8,
            }),
            sub,
        )
        .await;
    client.reply(corr).await
}

pub(crate) fn head(body: ServerBody) -> u64 {
    match body {
        ServerBody::Subscribed(subscribed) => match subscribed.head {
            SubHead::Queue { head_change_seq } => head_change_seq,
            other => panic!("not a queue head: {other:?}"),
        },
        other => panic!("not subscribed: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscribe_queue_snapshots_goes_live_follows_changes_and_resumes_from_its_cursor() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (session, running, a, b) = held(&master, &mut client).await;
        let sub = SubId(7);
        let at = head(subscribe(&mut client, sub, session, None).await);
        let ServerBody::QueueSnapshotPage(page) = client.push(sub).await else {
            panic!("a snapshot first");
        };
        assert_eq!(page.page, Page::Last);
        assert_eq!(page.cursor.change_seq, at);
        let ids: Vec<ItemId> = page.items.iter().map(|item| item.item_id).collect();
        for item in [running, a, b] {
            assert!(ids.contains(&item));
        }
        let ServerBody::Live(live) = client.push(sub).await else {
            panic!("live after the snapshot");
        };
        assert_eq!(live.next, at + 1);
        let c = enqueue(&mut client, session, "c").await;
        let ServerBody::QueueChanges(changes) = client.push(sub).await else {
            panic!("a live change");
        };
        let last = changes.changes.last().unwrap().change_seq;
        assert!(changes.changes.iter().all(|entry| entry.change_seq > at));
        assert!(
            changes.changes.iter().any(
                |entry| matches!(&entry.change, QueueChange::Upsert(item) if item.item_id == c)
            )
        );

        // A second sub from the first one's head replays only what came after it.
        let resumed = SubId(8);
        head(subscribe(&mut client, resumed, session, Some(at)).await);
        let ServerBody::QueueChanges(replayed) = client.push(resumed).await else {
            panic!("changes since the cursor, no snapshot");
        };
        assert_eq!(replayed.changes.last().unwrap().change_seq, last);
        let ServerBody::Live(live) = client.push(resumed).await else {
            panic!("live after the replay");
        };
        assert_eq!(live.next, last + 1);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscribe_queue_refuses_a_cursor_past_the_head_and_an_unknown_session() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let session = session(&master, &mut client).await;
        let refused = error(subscribe(&mut client, SubId(3), session, Some(1_000)).await);
        assert_eq!(
            refused.detail().unwrap(),
            Some(ErrorDetail::SubscriptionError {
                reason: SubscriptionErrorReason::CURSOR_MISMATCH
            })
        );
        let unknown = subscribe(&mut client, SubId(4), SessionId::from_bytes([9; 16]), None).await;
        assert_eq!(not_found(unknown), NotFoundEntity::SESSION);
        // The refused sub ids are free again.
        head(subscribe(&mut client, SubId(3), session, None).await);
        master.stop().await;
    })
    .await;
}
