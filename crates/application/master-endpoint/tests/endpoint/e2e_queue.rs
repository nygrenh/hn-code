//! `hn-code-client-runtime` against this endpoint for queues and uploads: a followed queue,
//! a stale-revision conflict the client rebases, and a long message uploaded then adopted.

use std::time::Duration;

use client_runtime::re_exports::{
    ClientConfig,
    view::{
        ConflictPolicy, Delivery, Intent, IntentReply, LaneKind, Mutation, Q, QueueMove, QueueView,
        TurnOverrides,
    },
};
use id_base::{ItemId, SessionId};
use protocol::{ClientBody, MoveQueueItem, MoveTo, ServerBody, WireCodec};

use crate::{
    client::Client,
    e2e::{BOUND, Connected, completed},
    fixture::{Master, Step, bounded, start_block, text, text_round},
    key,
};

async fn queue_view(
    connected: &mut Connected,
    session: Q<SessionId>,
    wanted: impl Fn(&QueueView) -> bool,
) -> QueueView {
    let until = tokio::time::Instant::now() + BOUND;
    loop {
        if let Some(view) = connected.handle.snapshot().queue(session)
            && wanted(view)
        {
            return view.as_ref().clone();
        }
        tokio::time::timeout_at(until, connected.handle.changed())
            .await
            .expect("the queue view changed in time")
            .unwrap();
    }
}

fn send(session: Q<SessionId>, markdown: &str) -> Intent {
    Intent::Mutate(Mutation::SendTurn {
        session,
        markdown: markdown.to_owned(),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    })
}

fn queued(view: &QueueView) -> Vec<ItemId> {
    view.lane(LaneKind::Turn, None)
        .map(|lane| lane.queued().map(|item| *item.id.id()).collect())
        .unwrap_or_default()
}

fn config(policy: ConflictPolicy) -> ClientConfig {
    ClientConfig {
        client_kind: String::from("cli"),
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
        conflict_policy: policy,
        ..ClientConfig::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_queue_edit_from_the_client_runtime_is_rebased_and_applied() {
    bounded(async {
        let master = Master::start().await;
        master
            .factory
            .provider
            .push(vec![start_block(), text("held"), Step::Hang]);
        let mut connected = Connected::start(&master, config(ConflictPolicy::Rebase)).await;
        let session = connected.session(&master).await;
        connected
            .handle
            .intent(Intent::OpenQueue {
                session,
                include_terminal: 8,
            })
            .unwrap();
        for body in ["hold", "a", "b"] {
            let intent = connected.handle.intent(send(session, body)).unwrap();
            assert!(matches!(
                completed(&mut connected.events, intent).await,
                IntentReply::Enqueued(..)
            ));
        }
        let view = queue_view(&mut connected, session, |view| queued(view).len() == 2).await;
        let [a, b] = queued(&view)[..] else {
            panic!("two queued items");
        };

        // Another device moves `b` first, so the client's revision 1 is stale.
        let mut other = Client::paired(&master, WireCodec::Postcard).await;
        match other
            .request(ClientBody::MoveQueueItem(MoveQueueItem {
                session_id: *session.id(),
                idempotency_key: key(),
                item_id: b,
                expected_revision: 1,
                to: MoveTo::Before(a),
            }))
            .await
        {
            ServerBody::QueueItemEdited(edited) => assert_eq!(edited.item.revision, 2),
            other => panic!("not moved: {other:?}"),
        }
        let intent = connected
            .handle
            .intent(Intent::Mutate(Mutation::MoveQueueItem {
                session,
                item: b,
                expected_revision: 1,
                to: QueueMove::Tail,
            }))
            .unwrap();
        let IntentReply::QueueItemEdited(item, _) = completed(&mut connected.events, intent).await
        else {
            panic!("the rebased move was applied");
        };
        assert_eq!(item.revision, 3);
        let view = queue_view(&mut connected, session, |view| {
            queued(view) == [a, b] && view.row(b).is_some_and(|row| row.item.revision == 3)
        })
        .await;
        assert!(view.row(b).unwrap().is_settled());
        connected.stop().await;
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_150_kb_message_from_the_client_runtime_is_uploaded_adopted_and_read_whole() {
    bounded(async {
        let master = Master::start().await;
        master.factory.provider.push(text_round("read"));
        let mut connected = Connected::start(&master, config(ConflictPolicy::Ask)).await;
        let session = connected.session(&master).await;
        let body: String = (0..150 * 1024)
            .map(|index| char::from(b"abcdefghijklmnopqrstuvwxyz \n"[index % 28]))
            .collect();
        let intent = connected.handle.intent(send(session, &body)).unwrap();
        assert!(matches!(
            completed(&mut connected.events, intent).await,
            IntentReply::Enqueued(..)
        ));
        let until = tokio::time::Instant::now() + BOUND;
        while master.factory.provider.user_texts().is_empty() {
            assert!(
                tokio::time::Instant::now() < until,
                "the turn reached the model"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // The note of the turn comes first.
        let texts = master.factory.provider.user_texts();
        assert!(texts.len() == 1 && texts[0].ends_with(&format!("]\n\n{body}")));
        connected.stop().await;
        master.stop().await;
    })
    .await;
}
