//! The outbound budget under held writes: responses are never dropped, and an unsubscribed
//! or never-subscribed session gets no frames (S3-2 §5.4).

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use id_base::SessionId;
use protocol::{
    ClientBody, Corr, DeltaMode, GetMasterInfo, ListQueue, Ping, ServerBody, SubId, Unsubscribe,
    WireCodec,
};
use tokio::sync::Semaphore;

use crate::{
    client::{Client, Incoming},
    fixture::{Master, Step, bounded, finish, start_block, text, text_round},
    session,
    streaming::{body, subscribe, subscribed, turn_finished},
    turn,
};

/// Subscribes `sub` to `session` and reads through its replay to `Live`.
pub(crate) async fn live(client: &mut Client, sub: SubId, session: SessionId, deltas: DeltaMode) {
    subscribed(client, sub, subscribe(session, None, deltas)).await;
    while !matches!(client.push(sub).await, ServerBody::Live(_)) {}
}

/// Holds every write with the writer parked on a Pong, so later frames queue behind it.
pub(crate) async fn hold_writes(master: &Master, client: &mut Client) -> Corr {
    master.gate.close();
    let corr = client
        .send(ClientBody::Ping(Ping { nonce: 1 }), SubId(0))
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    corr
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn responses_over_the_frame_budget_are_all_answered_while_pushes_saturate_it() {
    bounded(async {
        let master = Master::start_with(|parts| {
            parts.outbound_frames = 8;
            parts.sub_backlog_frames = 4;
        })
        .await;
        let release = Arc::new(Semaphore::new(0));
        let piece = "x".repeat(4 * 1024);
        let mut script = vec![start_block(), Step::Gate(Arc::clone(&release))];
        script.extend((0..40).map(|_| text(&piece)));
        script.extend(finish());
        master.factory.provider.push(script);
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        let sub = SubId(1);
        live(&mut client, sub, session, DeltaMode::On).await;
        client.request(turn(session, "flood")).await;
        let pong = hold_writes(&master, &mut client).await;
        release.add_permits(1);
        let mut asked = Vec::new();
        for index in 0..20 {
            let request = if index % 2 == 0 {
                ClientBody::GetMasterInfo(GetMasterInfo::default())
            } else {
                ClientBody::ListQueue(ListQueue {
                    session_id: session,
                    include_terminal: 4,
                })
            };
            asked.push((index, client.send(request, SubId(0)).await));
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
        master.gate.open();
        assert!(matches!(client.reply(pong).await, ServerBody::Pong(_)));
        for (index, corr) in asked {
            match (index % 2, client.reply(corr).await) {
                (0, ServerBody::MasterInfo(_)) | (1, ServerBody::QueuePage(_)) => {}
                (_, other) => panic!("request {index} not answered: {other:?}"),
            }
        }
        // The pushes did saturate the budget: deltas were dropped or the sub was reset.
        loop {
            match client.push(sub).await {
                ServerBody::DeltaGap(_) | ServerBody::SubscriptionReset(_) => break,
                ServerBody::SessionEvents(batch)
                    if batch.events.iter().any(|event| turn_finished(&body(event))) =>
                {
                    panic!("the turn finished without any drop or reset");
                }
                _ => {}
            }
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unsubscribe_purges_queued_frames_and_an_unsubscribed_session_sends_nothing() {
    bounded(async {
        let master = Master::start().await;
        master.factory.provider.push(text_round("reply"));
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let watched = session(&master, &mut client).await;
        let unwatched = session(&master, &mut client).await;
        let (dropped, kept) = (SubId(1), SubId(2));
        live(&mut client, dropped, watched, DeltaMode::On).await;
        live(&mut client, kept, watched, DeltaMode::On).await;
        let pong = hold_writes(&master, &mut client).await;
        let first = client.send(turn(watched, "one"), SubId(0)).await;
        let second = client.send(turn(unwatched, "two"), SubId(0)).await;
        // Both turns finish while the frames of both subs queue behind the held write.
        tokio::time::sleep(Duration::from_millis(1_000)).await;
        let unsubscribe = client
            .send(
                ClientBody::Unsubscribe(Unsubscribe {
                    target_sub: dropped,
                }),
                SubId(0),
            )
            .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        master.gate.open();

        let mut frames = Vec::new();
        let mut kept_finished = false;
        let mut answered = 0;
        let until = Instant::now() + Duration::from_secs(20);
        while !(kept_finished && answered == 4) {
            match client.next_until(until).await {
                Incoming::Frame(header, body) => {
                    if [pong, first, second, unsubscribe].contains(&header.corr) {
                        answered += 1;
                        if header.corr == unsubscribe {
                            assert!(matches!(body, ServerBody::Unsubscribed(_)));
                        }
                    }
                    if header.sub == kept
                        && let ServerBody::SessionEvents(batch) = &body
                        && batch
                            .events
                            .iter()
                            .any(|event| turn_finished(&crate::streaming::body(event)))
                    {
                        kept_finished = true;
                    }
                    frames.push(header);
                }
                Incoming::Closed => panic!("closed or timed out before every answer"),
            }
        }
        // Drain whatever else was queued.
        while let Incoming::Frame(header, _) = client
            .next_until(Instant::now() + Duration::from_millis(500))
            .await
        {
            frames.push(header);
        }
        assert!(
            frames.iter().all(|header| header.sub != dropped),
            "a frame of the unsubscribed sub was sent"
        );
        assert!(
            frames
                .iter()
                .all(|header| header.sub == SubId(0) || header.sub == kept),
            "only the kept sub and responses carry frames"
        );
        master.stop().await;
    })
    .await;
}
