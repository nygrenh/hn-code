//! Model servers over the wire: their settings, and the live place of a queued turn.

use std::sync::Arc;

use id_base::{ServerAddress, SessionId};
use protocol::{
    ClientBody, DeltaMode, ErrorCode, ListProfiles, ModelServerSettingsW, ModelServerW,
    ProfileList, QueueOrderCode, ServerBody, SetModelServer, SubId, TurnPhase, WireCodec,
};
use tokio::sync::Semaphore;

use crate::{
    client::{Client, error},
    fixture::{Master, Step, bounded, text_round},
    session,
    streaming::{events_until, subscribe, subscribed, turn_finished},
    turn,
};

const SUB: SubId = SubId(7);

fn change(address: &str, requests_at_once: Option<u16>) -> ClientBody {
    ClientBody::SetModelServer(SetModelServer {
        server: ModelServerW {
            address: ServerAddress::of_url(address).unwrap(),
            settings: ModelServerSettingsW {
                requests_at_once,
                order: QueueOrderCode::TAKE_TURNS,
                first_token_secs: 90,
            },
        },
    })
}

async fn profiles(client: &mut Client) -> ProfileList {
    match client
        .request(ClientBody::ListProfiles(ListProfiles {}))
        .await
    {
        ServerBody::ProfileList(list) => list,
        other => panic!("profiles not listed: {other:?}"),
    }
}

async fn enqueue(client: &mut Client, session: SessionId) {
    assert!(matches!(
        client.request(turn(session, "hello")).await,
        ServerBody::Enqueued(_)
    ));
}

/// Reads pushes until the turn is queued with this many ahead.
async fn queued(client: &mut Client, wanted: u32) {
    loop {
        if let ServerBody::TurnProgress(progress) = client.push(SUB).await
            && progress.phase == TurnPhase::QUEUED_FOR_MODEL
            && progress.ahead == Some(wanted)
        {
            return;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settings_round_trip_in_both_codecs_and_belong_to_the_address() {
    bounded(async {
        let master = Master::start().await;
        for codec in [WireCodec::Json, WireCodec::Postcard] {
            let mut client = Client::paired(&master, codec).await;
            session(&master, &mut client).await;
            let ServerBody::ModelServerInfo(saved) = client
                .request(change("https://API.openai.com/v1", Some(3)))
                .await
            else {
                panic!("server not changed");
            };
            let listed = profiles(&mut client).await;
            assert_eq!(listed.servers, std::slice::from_ref(&saved.server));
            assert!(
                listed
                    .profiles
                    .iter()
                    .all(|profile| profile.server == saved.server.address)
            );
            assert_eq!(saved.server.settings.requests_at_once, Some(3));
            assert_eq!(saved.server.settings.order, QueueOrderCode::TAKE_TURNS);
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_server_and_values_out_of_range_change_nothing() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        session(&master, &mut client).await;
        let before = profiles(&mut client).await.servers;
        let unknown = client.request(change("http://localhost:1", None)).await;
        assert_eq!(error(unknown).code, ErrorCode::NOT_FOUND);
        let mut bad_order = change("https://api.openai.com", None);
        let mut bad_time = change("https://api.openai.com", None);
        if let ClientBody::SetModelServer(set) = &mut bad_order {
            set.server.settings.order = QueueOrderCode::new(99);
        }
        if let ClientBody::SetModelServer(set) = &mut bad_time {
            set.server.settings.first_token_secs = 0;
        }
        for body in [
            change("https://api.openai.com", Some(0)),
            bad_order,
            bad_time,
        ] {
            assert_eq!(
                error(client.request(body).await).code,
                ErrorCode::INVALID_REQUEST
            );
        }
        assert_eq!(profiles(&mut client).await.servers, before);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn profiles_of_one_server_share_its_queue_and_every_client_sees_the_place() {
    bounded(async {
        let master = Master::start().await;
        let gate = Arc::new(Semaphore::new(0));
        let mut held = vec![Step::Gate(Arc::clone(&gate))];
        held.extend(text_round("first"));
        master.factory.provider.push(held);
        master.factory.provider.push(text_round("second"));
        let mut client = Client::paired(&master, WireCodec::Json).await;
        // Each session has a profile of its own.
        let first = session(&master, &mut client).await;
        let second = session(&master, &mut client).await;
        let one = client
            .request(change("https://api.openai.com", Some(1)))
            .await;
        assert!(matches!(one, ServerBody::ModelServerInfo(_)), "{one:?}");

        enqueue(&mut client, first).await;
        while master.factory.provider.user_texts().is_empty() {
            tokio::task::yield_now().await;
        }
        subscribed(&mut client, SUB, subscribe(second, None, DeltaMode::On)).await;
        enqueue(&mut client, second).await;
        queued(&mut client, 1).await;
        // A client that comes later sees the place too.
        let mut late = Client::paired(&master, WireCodec::Postcard).await;
        subscribed(&mut late, SUB, subscribe(second, None, DeltaMode::On)).await;
        queued(&mut late, 1).await;
        assert_eq!(master.factory.provider.user_texts().len(), 1);

        // More requests at once let the second in while the first still runs.
        let two = client
            .request(change("https://api.openai.com", Some(2)))
            .await;
        assert!(matches!(two, ServerBody::ModelServerInfo(_)), "{two:?}");
        events_until(&mut client, SUB, &mut Vec::new(), turn_finished).await;
        gate.add_permits(1);
        master.stop().await;
    })
    .await;
}
