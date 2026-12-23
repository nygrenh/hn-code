//! Streamed turns: replies over 64 KiB as blobs, replay in both codecs, `ReadBlob`,
//! backpressure (`SubscriptionReset`, `DeltaGap`), Stop rows and the R-14 escape case.

use std::{sync::Arc, time::Duration};

use event_records::{Content, EncodedRecord, EventBody};
use id_base::{ItemId, SessionId};
use protocol::{
    ClientBody, DeltaMode, ErrorCode, EventCursor, Follow, GapTarget, ItemState, ReadBlob,
    Replayed, ResetReason, ServerBody, Stop, StopScope, SubId, SubscribeSession, WireCodec,
    WireDigest, WireEvent,
};
use tokio::sync::Semaphore;

use crate::{
    client::{Client, error},
    fixture::{Master, Step, bounded, finish, start_block, text},
    key, session, turn,
};

pub(crate) fn subscribe(
    session: SessionId,
    after: Option<&WireEvent>,
    deltas: DeltaMode,
) -> ClientBody {
    ClientBody::SubscribeSession(SubscribeSession {
        session_id: session,
        from: EventCursor {
            after_seq: after.map_or(0, |event| event.seq),
            after_hash: after.map(|event| event.hash),
        },
        deltas,
        follow: Follow::Live,
    })
}

pub(crate) fn body(event: &WireEvent) -> EventBody {
    EncodedRecord::decode(event.record.as_slice().to_vec())
        .expect("record decodes")
        .record()
        .decode_body()
        .expect("body decodes")
}

/// Subscribes and checks `Subscribed`.
pub(crate) async fn subscribed(client: &mut Client, sub: SubId, request: ClientBody) {
    let corr = client.send(request, sub).await;
    match client.reply(corr).await {
        ServerBody::Subscribed(_) => {}
        other => panic!("not subscribed: {other:?}"),
    }
}

/// Collects events on `sub` until `done` holds for one; checks they are contiguous.
/// Later events of the same batch stay for the next read.
pub(crate) async fn events_until(
    client: &mut Client,
    sub: SubId,
    events: &mut Vec<WireEvent>,
    done: impl Fn(&EventBody) -> bool,
) {
    loop {
        let (header, frame) = client.push_frame(sub).await;
        let ServerBody::SessionEvents(mut batch) = frame else {
            continue;
        };
        let end = batch.events.iter().position(|event| done(&body(event)));
        let rest = batch
            .events
            .split_off(end.map_or(batch.events.len(), |end| end + 1));
        for event in std::mem::replace(&mut batch.events, rest) {
            if let Some(last) = events.last() {
                assert_eq!(event.seq, last.seq + 1, "events are contiguous");
            }
            events.push(event);
        }
        if end.is_some() {
            if !batch.events.is_empty() {
                client.put_back(header, ServerBody::SessionEvents(batch));
            }
            return;
        }
    }
}

pub(crate) fn turn_finished(body: &EventBody) -> bool {
    matches!(body, EventBody::TurnFinished(_))
}

fn block_started(body: &EventBody) -> bool {
    matches!(body, EventBody::BlockStarted(_))
}

async fn enqueue(client: &mut Client, session: SessionId, text: &str) -> ItemId {
    match client.request(turn(session, text)).await {
        ServerBody::Enqueued(enqueued) => enqueued.item.item_id,
        other => panic!("not enqueued: {other:?}"),
    }
}

async fn read_blob(
    client: &mut Client,
    session: SessionId,
    digest: WireDigest,
    chunk: u32,
) -> Vec<u8> {
    let mut data = Vec::new();
    loop {
        let read = ClientBody::ReadBlob(ReadBlob {
            session_id: session,
            digest,
            offset: data.len() as u64,
            len: chunk,
        });
        match client.request(read).await {
            ServerBody::BlobChunk(chunk) => {
                assert_eq!(chunk.offset, data.len() as u64);
                data.extend_from_slice(chunk.data.as_slice());
                if chunk.end == protocol::End::Eof {
                    assert_eq!(data.len() as u64, chunk.total_size);
                    return data;
                }
            }
            other => panic!("expected a chunk, got {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_one_mib_reply_is_a_blob_ref_replayed_in_both_codecs_and_read_back_in_chunks() {
    bounded(async {
        let master = Master::start().await;
        let piece = "0123456789abcdef".repeat(4 * 1024);
        let mut script = vec![start_block()];
        script.extend((0..16).map(|_| text(&piece)));
        script.extend(finish());
        master.factory.provider.push(script);
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        enqueue(&mut client, session, "write a lot").await;
        subscribed(
            &mut client,
            SubId(1),
            subscribe(session, None, DeltaMode::Off),
        )
        .await;
        let mut events = Vec::new();
        events_until(&mut client, SubId(1), &mut events, turn_finished).await;
        assert_eq!(events.first().map(|event| event.seq), Some(1));
        let blob = events
            .iter()
            .find_map(|event| match body(event) {
                EventBody::BlockCompleted(completed) => match completed.content {
                    Content::Blob { blob, .. } => Some(blob),
                    Content::Inline(_) => None,
                },
                _ => None,
            })
            .expect("the reply is a blob");
        assert_eq!(blob.size, 1024 * 1024);
        let digest = WireDigest::from_bytes(blob.digest.into_bytes());
        let data = read_blob(&mut client, session, digest, 48 * 1024).await;
        assert_eq!(integrity_base::BlobDigest::of(&data), blob.digest);

        let mut json = Client::paired(&master, WireCodec::Json).await;
        subscribed(
            &mut json,
            SubId(7),
            subscribe(session, None, DeltaMode::Off),
        )
        .await;
        let mut replayed = Vec::new();
        events_until(&mut json, SubId(7), &mut replayed, turn_finished).await;
        assert_eq!(replayed, events);
        let oversized = error(
            json.request(ClientBody::ReadBlob(ReadBlob {
                session_id: session,
                digest,
                offset: 0,
                len: 48 * 1024,
            }))
            .await,
        );
        assert_eq!(oversized.code, ErrorCode::INVALID_REQUEST);
        let data = read_blob(&mut json, session, digest, 32 * 1024).await;
        assert_eq!(integrity_base::BlobDigest::of(&data), blob.digest);
        let unknown = error(
            json.request(ClientBody::ReadBlob(ReadBlob {
                session_id: session,
                digest: WireDigest::from_bytes([1; 32]),
                offset: 0,
                len: 1024,
            }))
            .await,
        );
        assert_eq!(unknown.code, ErrorCode::NOT_FOUND);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_answers_targets_replays_by_key_and_reports_terminal_targets_as_no_ops() {
    bounded(async {
        let master = Master::start().await;
        master
            .factory
            .provider
            .push(vec![start_block(), text("partial"), Step::Hang]);
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        subscribed(
            &mut client,
            SubId(1),
            subscribe(session, None, DeltaMode::Off),
        )
        .await;
        let item = enqueue(&mut client, session, "run").await;
        let mut events = Vec::new();
        events_until(&mut client, SubId(1), &mut events, block_started).await;
        let stop_key = key();
        let stop = |scope| {
            ClientBody::Stop(Stop {
                session_id: session,
                idempotency_key: stop_key,
                scope,
            })
        };
        let first = match client.request(stop(StopScope::RunningTurn)).await {
            ServerBody::StopAccepted(accepted) => accepted,
            other => panic!("stop refused: {other:?}"),
        };
        assert_eq!(first.replayed, Replayed::No);
        assert_eq!(first.targets.len(), 1);
        assert!(first.targets.iter().all(|target| target.item_id == item));
        let again = match client.request(stop(StopScope::RunningTurn)).await {
            ServerBody::StopAccepted(accepted) => accepted,
            other => panic!("stop replay refused: {other:?}"),
        };
        assert_eq!(again.replayed, Replayed::Yes);
        assert_eq!(again.stop_item_id, first.stop_item_id);
        events_until(&mut client, SubId(1), &mut events, turn_finished).await;
        let terminal = ClientBody::Stop(Stop {
            session_id: session,
            idempotency_key: key(),
            scope: StopScope::Item(item),
        });
        match client.request(terminal).await {
            ServerBody::StopAccepted(accepted) => {
                let state = accepted.targets.first().map(|target| target.state.state);
                assert!(
                    accepted.targets.is_empty() || state == Some(ItemState::STOPPED),
                    "terminal target reported as is: {accepted:?}"
                );
            }
            other => panic!("terminal stop refused: {other:?}"),
        }
        let unknown = ClientBody::Stop(Stop {
            session_id: session,
            idempotency_key: key(),
            scope: StopScope::Item(ItemId::from_bytes([8; 16])),
        });
        assert_eq!(
            error(client.request(unknown).await).code,
            ErrorCode::NOT_FOUND
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lagging_sub_is_reset_and_resumes_gaplessly_from_its_cursor() {
    bounded(async {
        let master = Master::start_with(|parts| parts.sub_backlog_frames = 2).await;
        let release = Arc::new(Semaphore::new(0));
        let mut script = vec![start_block(), Step::Gate(Arc::clone(&release))];
        script.extend((0..4).map(|round| text(&format!("part {round} "))));
        script.extend(finish());
        master.factory.provider.push(script);
        master
            .factory
            .provider
            .push(crate::fixture::text_round("more"));
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        subscribed(
            &mut client,
            SubId(1),
            subscribe(session, None, DeltaMode::Off),
        )
        .await;
        enqueue(&mut client, session, "go").await;
        let mut events = Vec::new();
        events_until(&mut client, SubId(1), &mut events, block_started).await;
        for _ in 0..4 {
            enqueue(&mut client, session, "again").await;
        }
        master.gate.close();
        release.add_permits(1);
        tokio::time::sleep(Duration::from_millis(800)).await;
        master.gate.open();
        let reset = loop {
            match client.push(SubId(1)).await {
                ServerBody::SubscriptionReset(reset) => break reset,
                ServerBody::SessionEvents(batch) => events.extend(batch.events),
                _ => {}
            }
        };
        assert_eq!(reset.reason, ResetReason::LAGGED);
        let last = events.last().cloned().expect("events before the reset");
        subscribed(
            &mut client,
            SubId(2),
            subscribe(session, Some(&last), DeltaMode::Off),
        )
        .await;
        let finished = std::cell::Cell::new(
            events
                .iter()
                .filter(|event| turn_finished(&body(event)))
                .count(),
        );
        events_until(&mut client, SubId(2), &mut events, |body| {
            if turn_finished(body) {
                finished.set(finished.get() + 1);
            }
            finished.get() == 5
        })
        .await;
        for pair in events.windows(2) {
            if let [first, second] = pair {
                assert_eq!(second.seq, first.seq + 1, "no gap after the resume");
            }
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropped_deltas_are_announced_as_a_gap_then_healed_by_a_block_snapshot() {
    bounded(async {
        let master = Master::start_with(|parts| parts.outbound_bytes = 32 * 1024).await;
        let deltas = Arc::new(Semaphore::new(0));
        let done = Arc::new(Semaphore::new(0));
        let piece = "x".repeat(5 * 1024);
        let mut script = vec![start_block(), Step::Gate(Arc::clone(&deltas))];
        script.extend((0..8).map(|_| text(&piece)));
        script.push(Step::Gate(Arc::clone(&done)));
        script.extend(finish());
        master.factory.provider.push(script);
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        subscribed(
            &mut client,
            SubId(1),
            subscribe(session, None, DeltaMode::On),
        )
        .await;
        enqueue(&mut client, session, "stream").await;
        let mut events = Vec::new();
        events_until(&mut client, SubId(1), &mut events, block_started).await;
        let block = events
            .iter()
            .find_map(|event| match body(event) {
                EventBody::BlockStarted(started) => Some(started.block_id),
                _ => None,
            })
            .unwrap();
        master.gate.close();
        deltas.add_permits(1);
        tokio::time::sleep(Duration::from_millis(800)).await;
        master.gate.open();
        let mut streamed = 0_usize;
        let mut gapped = false;
        let snapshot = loop {
            match client.push(SubId(1)).await {
                ServerBody::BlockDelta(delta) if !gapped => streamed += delta.text.len(),
                ServerBody::DeltaGap(gap) => {
                    assert_eq!(gap.target, GapTarget::Block(block));
                    gapped = true;
                }
                ServerBody::BlockSnapshot(snapshot) => break snapshot,
                _ => {}
            }
        };
        assert!(gapped, "a gap came before the snapshot");
        assert!(streamed < 8 * piece.len(), "some deltas were dropped");
        assert_eq!(snapshot.block_id, block);
        assert_eq!(
            snapshot.omitted_prefix_bytes + snapshot.text.len() as u64,
            8 * piece.len() as u64
        );
        done.add_permits(1);
        events_until(&mut client, SubId(1), &mut events, turn_finished).await;
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn escape_heavy_text_fits_json_frames_as_a_trimmed_snapshot() {
    bounded(async {
        let master = Master::start().await;
        let control = "\u{1}".repeat(24 * 1024);
        master
            .factory
            .provider
            .push(vec![start_block(), text(&control), Step::Hang]);
        let mut client = Client::paired(&master, WireCodec::Json).await;
        // Inline, the same text cannot be sent in JSON: a client must switch to PutBlob.
        let parts = protocol::FrameHeaderParts {
            corr: protocol::Corr(1),
            ..protocol::FrameHeaderParts::default()
        };
        let encoded = protocol::Codec::encode(
            &codec_json::JsonCodec,
            parts,
            &protocol::Body::Client(turn(SessionId::from_bytes([1; 16]), &control)),
            protocol::MAX_BODY,
        );
        assert!(
            encoded.is_err(),
            "escaped inline text does not fit a JSON frame"
        );
        let session = session(&master, &mut client).await;
        subscribed(
            &mut client,
            SubId(1),
            subscribe(session, None, DeltaMode::Off),
        )
        .await;
        enqueue(&mut client, session, "escape").await;
        let mut events = Vec::new();
        events_until(&mut client, SubId(1), &mut events, block_started).await;
        // Let the delta reach the open-block buffer, then join late with deltas.
        tokio::time::sleep(Duration::from_millis(300)).await;
        subscribed(
            &mut client,
            SubId(2),
            subscribe(session, None, DeltaMode::On),
        )
        .await;
        let snapshot = loop {
            if let ServerBody::BlockSnapshot(snapshot) = client.push(SubId(2)).await {
                break snapshot;
            }
        };
        assert!(!snapshot.text.is_empty());
        assert!(
            snapshot.omitted_prefix_bytes > 0,
            "the tail was trimmed to fit"
        );
        assert_eq!(
            snapshot.omitted_prefix_bytes + snapshot.text.len() as u64,
            control.len() as u64
        );
        let stop = ClientBody::Stop(Stop {
            session_id: session,
            idempotency_key: key(),
            scope: StopScope::Everything,
        });
        assert!(matches!(
            client.request(stop).await,
            ServerBody::StopAccepted(_)
        ));
        master.stop().await;
    })
    .await;
}
