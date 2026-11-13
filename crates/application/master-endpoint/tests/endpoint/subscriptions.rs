//! Subscription admission and the session-list feed (S3-2 §3.7, §7.3 further negatives).

use protocol::{
    CatalogChange, ClientBody, DeltaMode, ErrorCode, ErrorDetail, EventCursor, Follow, Page,
    ServerBody, SubHead, SubId, SubscribeSession, SubscribeSessionList, SubscriptionErrorReason,
    Unsubscribe, WireCodec, WireEventHash,
};

use crate::{
    client::{Client, error},
    fixture::{Master, bounded},
    session,
    streaming::{subscribe, subscribed},
};

fn sub_error(body: ServerBody) -> Option<ErrorDetail> {
    error(body).detail().unwrap()
}

fn list(from: Option<u64>) -> ClientBody {
    ClientBody::SubscribeSessionList(SubscribeSessionList {
        from: from.map(|seq| protocol::FeedCursor { seq }),
        project_id: None,
        include_archived: protocol::Archived::Yes,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_too_many_and_mismatched_cursors_are_refused() {
    bounded(async {
        let master = Master::start_with(|parts| parts.max_subscriptions = 2).await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        subscribed(
            &mut client,
            SubId(1),
            subscribe(session, None, DeltaMode::Off),
        )
        .await;
        let corr = client
            .send(subscribe(session, None, DeltaMode::Off), SubId(1))
            .await;
        assert_eq!(
            sub_error(client.reply(corr).await),
            Some(ErrorDetail::SubscriptionError {
                reason: SubscriptionErrorReason::DUPLICATE_SUB
            })
        );
        subscribed(&mut client, SubId(2), list(None)).await;
        let corr = client
            .send(subscribe(session, None, DeltaMode::Off), SubId(3))
            .await;
        assert_eq!(
            sub_error(client.reply(corr).await),
            Some(ErrorDetail::SubscriptionError {
                reason: SubscriptionErrorReason::TOO_MANY
            })
        );
        match client
            .request(ClientBody::Unsubscribe(Unsubscribe {
                target_sub: SubId(2),
            }))
            .await
        {
            ServerBody::Unsubscribed(done) => assert_eq!(done.target_sub, SubId(2)),
            other => panic!("not unsubscribed: {other:?}"),
        }
        let beyond = ClientBody::SubscribeSession(SubscribeSession {
            session_id: session,
            from: EventCursor {
                after_seq: 10_000,
                after_hash: None,
            },
            deltas: DeltaMode::Off,
            follow: Follow::Live,
        });
        let corr = client.send(beyond, SubId(3)).await;
        assert_eq!(
            sub_error(client.reply(corr).await),
            Some(ErrorDetail::SubscriptionError {
                reason: SubscriptionErrorReason::CURSOR_MISMATCH
            })
        );
        let wrong_hash = ClientBody::SubscribeSession(SubscribeSession {
            session_id: session,
            from: EventCursor {
                after_seq: 1,
                after_hash: Some(WireEventHash::from_bytes([0xee; 32])),
            },
            deltas: DeltaMode::Off,
            follow: Follow::Live,
        });
        let corr = client.send(wrong_hash, SubId(3)).await;
        assert_eq!(
            sub_error(client.reply(corr).await),
            Some(ErrorDetail::SubscriptionError {
                reason: SubscriptionErrorReason::CURSOR_MISMATCH
            })
        );
        let gone = error(
            client
                .request(ClientBody::Unsubscribe(Unsubscribe {
                    target_sub: SubId(9),
                }))
                .await,
        );
        assert_eq!(gone.code, ErrorCode::NOT_FOUND);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_session_list_starts_with_a_snapshot_then_streams_changes() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let first = session(&master, &mut client).await;
        let corr = client.send(list(None), SubId(4)).await;
        let head = match client.reply(corr).await {
            ServerBody::Subscribed(subscribed) => match subscribed.head {
                SubHead::Feed { head_seq } => head_seq,
                other => panic!("not a feed head: {other:?}"),
            },
            other => panic!("not subscribed: {other:?}"),
        };
        let snapshot = loop {
            if let ServerBody::SessionListSnapshotPage(page) = client.push(SubId(4)).await {
                assert_eq!(page.page, Page::Last);
                break page;
            }
        };
        assert_eq!(snapshot.cursor.seq, head);
        assert!(snapshot.sessions.iter().any(|row| row.session_id == first));
        assert_eq!(snapshot.projects.len(), 1);
        match client.push(SubId(4)).await {
            ServerBody::Live(live) => assert_eq!(live.next, head + 1),
            other => panic!("expected live, got {other:?}"),
        }
        let mut other = Client::paired(&master, WireCodec::Postcard).await;
        let second = session(&master, &mut other).await;
        let added = loop {
            if let ServerBody::SessionListChanges(changes) = client.push(SubId(4)).await {
                let found = changes.changes.iter().any(|entry| {
                    matches!(&entry.change, CatalogChange::SessionUpsert(row) if row.session_id == second)
                });
                if found {
                    break changes;
                }
            }
        };
        assert!(added.changes.iter().all(|entry| entry.seq > head));
        // Resuming from the head sends changes, not a snapshot.
        let corr = client.send(list(Some(head)), SubId(5)).await;
        assert!(matches!(client.reply(corr).await, ServerBody::Subscribed(_)));
        match client.push(SubId(5)).await {
            ServerBody::SessionListChanges(_) => {}
            other => panic!("expected changes after the cursor, got {other:?}"),
        }
        master.stop().await;
    })
    .await;
}
