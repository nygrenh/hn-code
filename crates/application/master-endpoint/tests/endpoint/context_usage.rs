//! Context usage through the endpoint: live values, slow readers, reconnects, one-time reads.

use std::time::Duration;

use id_base::SessionId;
use protocol::{
    ClientBody, ContextUsageW, DeltaMode, GetSession, ServerBody, SubId, SummaryHoldW,
    UsageWindowW, WireCodec,
};

use crate::{
    backpressure::{hold_writes, live},
    client::Client,
    fixture::{Master, bounded, text_round},
    session,
    streaming::{body, turn_finished},
    turn,
};

const SUB: SubId = SubId(1);

async fn usage(client: &mut Client, wanted: impl Fn(&ContextUsageW) -> bool) -> ContextUsageW {
    loop {
        if let ServerBody::ContextUsagePush(push) = client.push(SUB).await
            && wanted(&push.usage)
        {
            return push.usage;
        }
    }
}

async fn detail(client: &mut Client, session_id: SessionId) -> protocol::SessionDetail {
    match client
        .request(ClientBody::GetSession(GetSession { session_id }))
        .await
    {
        ServerBody::SessionDetail(detail) => detail,
        other => panic!("no detail: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_value_follows_live_and_status_and_a_reconnect_gets_it_again() {
    bounded(async {
        let master = Master::start().await;
        master.factory.provider.push(text_round("reply"));
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let session = session(&master, &mut client).await;
        live(&mut client, SUB, session, DeltaMode::Off).await;
        assert!(matches!(
            client.push(SUB).await,
            ServerBody::SessionStatusPush(_)
        ));
        let ServerBody::ContextUsagePush(first) = client.push(SUB).await else {
            panic!("expected the first value");
        };
        assert_eq!(first.usage.leaf_turn_id, None);
        assert_eq!(first.usage.hold, SummaryHoldW::None);
        // The fixture's profile has no window, so nothing invents a percentage.
        assert!(matches!(first.usage.window, UsageWindowW::Unknown { .. }));

        client.request(turn(session, "hi")).await;
        let leaf = loop {
            if let ServerBody::SessionEvents(batch) = client.push(SUB).await
                && let Some(end) = batch
                    .events
                    .iter()
                    .find(|event| turn_finished(&body(event)))
            {
                break end.seq;
            }
        };
        let after = usage(&mut client, |usage| usage.head_seq >= leaf).await;
        assert!(after.leaf_turn_id.is_some());

        let mut again = Client::paired(&master, WireCodec::Postcard).await;
        live(&mut again, SUB, session, DeltaMode::Off).await;
        let repeated = usage(&mut again, |_| true).await;
        assert_eq!(repeated.used, after.used);
        assert_eq!(repeated.leaf_turn_id, after.leaf_turn_id);

        let one = detail(&mut again, session).await;
        let context = one.context.expect("measured");
        assert_eq!(
            (context.used, context.leaf_turn_id),
            (after.used, one.active_leaf)
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_up_client_gets_only_the_newest_value() {
    bounded(async {
        let master = Master::start().await;
        for text in ["one", "two", "three"] {
            master.factory.provider.push(text_round(text));
        }
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        live(&mut client, SUB, session, DeltaMode::Off).await;
        usage(&mut client, |_| true).await;
        let pong = hold_writes(&master, &mut client).await;
        for text in ["a", "b", "c"] {
            client.send(turn(session, text), SubId(0)).await;
        }
        // All three turns end, and their values queue behind the held write.
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        master.gate.open();
        client.reply(pong).await;
        let mut ended = 0;
        let mut values = Vec::new();
        while ended < 3 || values.is_empty() {
            match client.push(SUB).await {
                ServerBody::SessionEvents(batch) => {
                    let ends = batch
                        .events
                        .iter()
                        .filter(|event| turn_finished(&body(event)));
                    ended += ends.count();
                }
                ServerBody::ContextUsagePush(push) => values.push(push.usage),
                _ => {}
            }
        }
        assert_eq!(values.len(), 1, "older values were replaced");
        let current = detail(&mut client, session).await;
        assert_eq!(values[0].leaf_turn_id, current.active_leaf);
        master.stop().await;
    })
    .await;
}
