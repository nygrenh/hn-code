//! Decode failures (S3-2 §7.1, §7.3 row 6): error frames keep the connection usable; an
//! unreadable header, or 8 `invalid_frame` errors within 60 s, end it with `Goodbye`.

use std::time::Duration;

use protocol::{
    ClientBody, Corr, ErrorCode, ErrorDetail, FrameFlags, FrameHeader, GoodbyeReason,
    InvalidFrameReason, Kind, ListProjects, RejectReason, ServerBody, SubId, WireCodec, WireError,
};

use crate::{
    client::{Client, Incoming, device_key, error},
    fixture::{Master, bounded},
};

fn frame(kind: Kind, flags: FrameFlags, corr: u32, body: &[u8]) -> Vec<u8> {
    let header = FrameHeader {
        flags,
        kind,
        corr: Corr(corr),
        sub: SubId(0),
        len: u32::try_from(body.len()).unwrap(),
    };
    let mut frame = header.to_bytes().to_vec();
    frame.extend_from_slice(body);
    frame
}

/// The postcard body of `ListProjects{include_archived: No}`: one variant byte.
const LIST_PROJECTS: &[u8] = &[0];

async fn answer(client: &mut Client, corr: u32) -> WireError {
    error(client.reply(Corr(corr)).await)
}

fn frame_reason(error: &WireError) -> Option<InvalidFrameReason> {
    match error.detail().unwrap() {
        Some(ErrorDetail::InvalidFrame { reason }) => Some(reason),
        _ => None,
    }
}

async fn still_usable(client: &mut Client) {
    let list = client
        .request(ClientBody::ListProjects(ListProjects {
            include_archived: protocol::Archived::No,
        }))
        .await;
    assert!(
        matches!(list, ServerBody::ProjectList(_)),
        "connection still usable: {list:?}"
    );
}

async fn goodbye(client: &mut Client) -> GoodbyeReason {
    loop {
        match client.next().await {
            Incoming::Frame(_, ServerBody::Goodbye(goodbye)) => return goodbye.reason,
            Incoming::Frame(..) => {}
            Incoming::Closed => panic!("closed without a goodbye"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readable_headers_with_bad_bodies_get_error_frames_and_the_connection_stays_open() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        client
            .send_plain(frame(
                Kind::LIST_PROJECTS,
                FrameFlags::empty(),
                901,
                &[7, 7, 7],
            ))
            .await;
        assert!(matches!(
            frame_reason(&answer(&mut client, 901).await),
            Some(InvalidFrameReason::BODY_DECODE | InvalidFrameReason::TRAILING_BYTES)
        ));
        still_usable(&mut client).await;
        client
            .send_plain(frame(
                Kind::LIST_PROJECTS,
                FrameFlags::empty(),
                902,
                &[0, 0],
            ))
            .await;
        assert_eq!(
            frame_reason(&answer(&mut client, 902).await),
            Some(InvalidFrameReason::TRAILING_BYTES)
        );
        still_usable(&mut client).await;
        client
            .send_plain(frame(
                Kind::LIST_PROJECTS,
                FrameFlags::from_bits(0x80),
                903,
                LIST_PROJECTS,
            ))
            .await;
        assert_eq!(
            frame_reason(&answer(&mut client, 903).await),
            Some(InvalidFrameReason::RESERVED_FLAGS)
        );
        still_usable(&mut client).await;
        client
            .send_plain(frame(Kind::new(0x7123), FrameFlags::empty(), 904, &[1, 2]))
            .await;
        let unknown = answer(&mut client, 904).await;
        assert_eq!(unknown.code, ErrorCode::UNSUPPORTED_MESSAGE);
        still_usable(&mut client).await;
        client
            .send_plain(frame(Kind::PONG, FrameFlags::empty(), 905, &[0, 0]))
            .await;
        assert_eq!(
            frame_reason(&answer(&mut client, 905).await),
            Some(InvalidFrameReason::UNEXPECTED_KIND)
        );
        still_usable(&mut client).await;
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unpaired_body_over_four_kib_is_an_oversize_error() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::unpaired(&master, WireCodec::Postcard).await;
        client
            .send_plain(frame(Kind::PAIR, FrameFlags::empty(), 7, &[0; 5_000]))
            .await;
        assert_eq!(
            frame_reason(&answer(&mut client, 7).await),
            Some(InvalidFrameReason::OVERSIZE)
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_header_ends_the_connection_with_a_protocol_goodbye() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let mut bad_version = frame(Kind::LIST_PROJECTS, FrameFlags::empty(), 1, LIST_PROJECTS);
        if let Some(hver) = bad_version.first_mut() {
            *hver = 9;
        }
        client.send_plain(bad_version).await;
        assert_eq!(goodbye(&mut client).await, GoodbyeReason::PROTOCOL_ERROR);
        assert!(client.closes_within(Duration::from_secs(5)).await);

        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let mut short = frame(Kind::LIST_PROJECTS, FrameFlags::empty(), 1, LIST_PROJECTS);
        short.extend_from_slice(&[1, 2, 3]);
        client.send_plain(short).await;
        assert_eq!(goodbye(&mut client).await, GoodbyeReason::PROTOCOL_ERROR);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eight_invalid_frames_within_a_minute_end_the_connection() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        for corr in 1..=7 {
            client
                .send_plain(frame(
                    Kind::LIST_PROJECTS,
                    FrameFlags::empty(),
                    corr,
                    &[9, 9],
                ))
                .await;
            answer(&mut client, corr).await;
        }
        still_usable(&mut client).await;
        client
            .send_plain(frame(Kind::LIST_PROJECTS, FrameFlags::empty(), 8, &[9, 9]))
            .await;
        assert_eq!(goodbye(&mut client).await, GoodbyeReason::PROTOCOL_ERROR);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_malformed_hello_is_rejected_as_invalid_hello() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::handshake(
            &master,
            device_key(),
            master.runtime.master_id(),
            WireCodec::Postcard,
        )
        .await
        .unwrap();
        client
            .send_plain(frame(Kind::HELLO, FrameFlags::empty(), 0, b"{not json"))
            .await;
        let reject = client.bootstrap_answer().await.expect("an answer");
        match reject {
            codec_json::ServerBootstrap::Reject(reject) => {
                assert_eq!(reject.code.reason(), Some(RejectReason::InvalidHello));
            }
            codec_json::ServerBootstrap::Welcome(_) => panic!("a malformed hello was welcomed"),
        }
        assert!(client.closes_within(Duration::from_secs(5)).await);
        master.stop().await;
    })
    .await;
}
