//! Queue edits from two clients, each holding a live `SubscribeQueue`: every edit is
//! answered while `QueueChanges` interleave on the same connection.

use std::collections::BTreeSet;

use protocol::{
    CancelQueueItem, ClientBody, Corr, Delivery, MessageContent, MoveTo, ReplaceQueueItem,
    ServerBody, SetQueueItemOptions, SubId, WireCodec,
};

use crate::{
    client::Client,
    fixture::{Master, bounded},
    key,
    queue::{enqueue, head, held, move_item, subscribe},
};

/// Reads `sub` until every seq in `wanted` arrived as a change; checks they ascend.
async fn feed_covers(client: &mut Client, sub: SubId, wanted: &BTreeSet<u64>) {
    let mut seen = BTreeSet::new();
    let mut last = 0;
    while !wanted.is_subset(&seen) {
        if let ServerBody::QueueChanges(changes) = client.push(sub).await {
            for entry in changes.changes {
                assert!(entry.change_seq > last, "changes ascend");
                last = entry.change_seq;
                seen.insert(entry.change_seq);
            }
        }
    }
}

async fn edited_seq(client: &mut Client, corr: Corr) -> u64 {
    match client.reply(corr).await {
        ServerBody::QueueItemEdited(edited) => edited.queue_change_seq,
        other => panic!("edit not answered: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edits_from_two_subscribed_clients_are_all_answered_and_seen_by_both_feeds() {
    bounded(async {
        let master = Master::start().await;
        let mut first = Client::paired(&master, WireCodec::Postcard).await;
        let mut second = Client::paired(&master, WireCodec::Json).await;
        let (session, _running, a, b) = held(&master, &mut first).await;
        let c = enqueue(&mut first, session, "c").await;
        let sub = SubId(3);
        for client in [&mut first, &mut second] {
            head(subscribe(client, sub, session, None).await);
            while !matches!(client.push(sub).await, ServerBody::Live(_)) {}
        }
        // Pipelined on one connection, without waiting for replies or feed frames.
        let edits = [
            ClientBody::MoveQueueItem(move_item(session, b, 1, MoveTo::Before(a))),
            ClientBody::ReplaceQueueItem(ReplaceQueueItem {
                session_id: session,
                idempotency_key: key(),
                item_id: a,
                expected_revision: 1,
                content: MessageContent::Inline {
                    markdown: String::from("a, edited"),
                },
                attachments: Vec::new(),
            }),
            ClientBody::SetQueueItemOptions(SetQueueItemOptions {
                session_id: session,
                idempotency_key: key(),
                item_id: a,
                expected_revision: 2,
                delivery: Some(Delivery::Steer),
                overrides: None,
            }),
            ClientBody::CancelQueueItem(CancelQueueItem {
                session_id: session,
                idempotency_key: key(),
                item_id: b,
                expected_revision: Some(2),
            }),
        ];
        let mut corrs = Vec::new();
        for edit in edits {
            corrs.push(first.send(edit, protocol::SubId(0)).await);
        }
        let racing = second
            .send(
                ClientBody::MoveQueueItem(move_item(session, c, 1, MoveTo::Head)),
                protocol::SubId(0),
            )
            .await;
        let mut wanted = BTreeSet::new();
        for corr in corrs {
            wanted.insert(edited_seq(&mut first, corr).await);
        }
        wanted.insert(edited_seq(&mut second, racing).await);
        assert_eq!(wanted.len(), 5, "each edit has its own change");
        feed_covers(&mut first, sub, &wanted).await;
        feed_covers(&mut second, sub, &wanted).await;
        master.stop().await;
    })
    .await;
}
