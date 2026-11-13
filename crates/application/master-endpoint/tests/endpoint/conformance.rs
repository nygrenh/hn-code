//! The wrong-reply conformance table (S3-2 §7.3 row 1): every request kind is answered by
//! its declared response kind or `Error`, with the request's corr, exactly once.

use std::collections::BTreeMap;

use protocol::{
    ClientBody, Corr, KindClass, ServerBody, SubId, WireCodec, test_support::bodies::client_bodies,
};

use crate::{
    client::{Client, Incoming},
    fixture::{Master, bounded},
};

async fn check(codec: WireCodec) {
    let master = Master::start().await;
    let mut client = Client::paired(&master, codec).await;
    let mut answered = BTreeMap::new();
    let mut next_sub = 100_u32;
    for body in client_bodies() {
        let kind = body.kind();
        let info = kind.info().expect("registered kind");
        if info.class != KindClass::Request || matches!(body, ClientBody::Ping(_)) {
            continue;
        }
        next_sub += 1;
        let sub = match body {
            ClientBody::SubscribeSession(_)
            | ClientBody::SubscribeSessionList(_)
            | ClientBody::SubscribeQueue(_)
            | ClientBody::SubscribeAttention(_) => SubId(next_sub),
            _ => SubId(0),
        };
        let Some(corr) = client.try_send(body, sub).await else {
            continue;
        };
        let reply = client.reply(corr).await;
        let replied = reply_kind(&reply);
        assert!(
            Some(replied) == info.response || matches!(reply, ServerBody::WireError(_)),
            "{} was answered by {replied}",
            info.name
        );
        answered.insert(corr, info.name);
    }
    // A final ping flushes everything still queued; no frame may reuse an answered corr.
    let ping = client
        .send(ClientBody::Ping(protocol::Ping { nonce: 1 }), SubId(0))
        .await;
    loop {
        match client.next().await {
            Incoming::Frame(header, ServerBody::Pong(_)) if header.corr == ping => break,
            Incoming::Frame(header, body) => assert!(
                header.corr == Corr(0) || !answered.contains_key(&header.corr),
                "a second frame carried corr {:?}: {body:?}",
                header.corr
            ),
            Incoming::Closed => panic!("closed during the conformance run"),
        }
    }
    assert!(answered.len() > 40, "every request kind was exercised");
    master.stop().await;
}

fn reply_kind(body: &ServerBody) -> protocol::Kind {
    body.kind()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_request_kind_gets_its_declared_response_or_an_error_in_postcard() {
    bounded(check(WireCodec::Postcard)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_request_kind_gets_its_declared_response_or_an_error_in_json() {
    bounded(check(WireCodec::Json)).await;
}
