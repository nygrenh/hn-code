//! Upload adoption (S3-3 §7.3): an enqueue naming a finished upload registers it, the
//! model reads the full text, and the blob outlives a restart.

use std::time::{Duration, Instant};

use id_base::{IdempotencyKey, ItemId, SessionId, UploadId};
use integrity_base::BlobDigest;
use protocol::{
    BlobRefW, ClientBody, EnqueueTurn, ErrorDetail, ItemState, ListQueue, MessageContent,
    NotFoundEntity, PutBlobBegin, PutBlobChunk, PutBlobFinish, ReadBlob, ServerBody, TurnItem,
    TurnOverrides, WireBytes, WireCodec, WireDigest,
};

use crate::{
    client::{Client, device_key, error, hello},
    fixture::{Master, bounded, text_round},
    key, session,
};

/// Bytes per chunk, below both codecs' chunk bound.
const CHUNK: usize = 16 * 1024;

fn long_text(size: usize) -> String {
    (0..size)
        .map(|index| char::from(b"abcdefghijklmnopqrstuvwxyz \n"[index % 28]))
        .collect()
}

/// Uploads `bytes` through `PutBlob*` and returns the stored blob.
async fn upload(client: &mut Client, session: SessionId, bytes: &[u8]) -> BlobRefW {
    let digest = WireDigest::from_bytes(BlobDigest::of(bytes).into_bytes());
    let upload: UploadId = match client
        .request(ClientBody::PutBlobBegin(PutBlobBegin {
            session_id: session,
            size: bytes.len() as u64,
            digest,
            media_type: String::from("text/markdown"),
            name: None,
            idempotency_key: key(),
        }))
        .await
    {
        ServerBody::PutBlobReady(ready) => ready.upload_id,
        other => panic!("not ready: {other:?}"),
    };
    for offset in (0..bytes.len()).step_by(CHUNK) {
        let end = (offset + CHUNK).min(bytes.len());
        match client
            .request(ClientBody::PutBlobChunk(PutBlobChunk {
                upload_id: upload,
                offset: offset as u64,
                data: WireBytes::new(bytes[offset..end].to_vec()),
            }))
            .await
        {
            ServerBody::PutBlobAck(_) => {}
            other => panic!("chunk not acknowledged: {other:?}"),
        }
    }
    match client
        .request(ClientBody::PutBlobFinish(PutBlobFinish {
            upload_id: upload,
        }))
        .await
    {
        ServerBody::BlobStored(stored) => stored.blob,
        other => panic!("not stored: {other:?}"),
    }
}

fn blob_turn(session: SessionId, blob: &BlobRefW, idempotency_key: IdempotencyKey) -> ClientBody {
    ClientBody::EnqueueTurn(EnqueueTurn {
        session_id: session,
        idempotency_key,
        item: TurnItem {
            content: MessageContent::Blob {
                blob: blob.clone(),
                preview: String::from("the preview"),
            },
            attachments: Vec::new(),
            overrides: TurnOverrides::default(),
            delivery: protocol::Delivery::NextTurn,
        },
    })
}

async fn finished(client: &mut Client, session: SessionId, item: ItemId) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let listed = client
            .request(ClientBody::ListQueue(ListQueue {
                session_id: session,
                include_terminal: 16,
            }))
            .await;
        let ServerBody::QueuePage(page) = listed else {
            panic!("not listed: {listed:?}");
        };
        if page
            .items
            .iter()
            .any(|row| row.item_id == item && row.state.state == ItemState::SUCCEEDED)
        {
            return;
        }
        assert!(Instant::now() < until, "the turn never finished");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn read_all(client: &mut Client, session: SessionId, digest: WireDigest) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let read = client
            .request(ClientBody::ReadBlob(ReadBlob {
                session_id: session,
                digest,
                offset: bytes.len() as u64,
                len: CHUNK as u32,
            }))
            .await;
        match read {
            ServerBody::BlobChunk(chunk) => {
                bytes.extend_from_slice(chunk.data.as_slice());
                if chunk.end == protocol::End::Eof {
                    return bytes;
                }
            }
            other => panic!("not read: {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_enqueued_150_kb_upload_is_adopted_the_model_reads_it_whole_and_it_outlives_a_restart() {
    bounded(async {
        let master = Master::start().await;
        master.factory.provider.push(text_round("read it all"));
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        let body = long_text(150 * 1024);
        let blob = upload(&mut client, session, body.as_bytes()).await;
        let item = match client.request(blob_turn(session, &blob, key())).await {
            ServerBody::Enqueued(enqueued) => enqueued.item.item_id,
            other => panic!("not enqueued: {other:?}"),
        };
        finished(&mut client, session, item).await;
        // The note of the turn comes first.
        let texts = master.factory.provider.user_texts();
        assert!(texts.len() == 1 && texts[0].ends_with(&format!("]\n\n{body}")));
        drop(client);

        let master = master.restart().await;
        // Another device reads it: the blob is a session blob now, not one device's upload.
        let mut other = Client::paired(&master, WireCodec::Json).await;
        assert_eq!(
            read_all(&mut other, session, blob.digest).await,
            body.as_bytes()
        );
        match other.request(blob_turn(session, &blob, key())).await {
            ServerBody::Enqueued(_) => {}
            other => panic!("a registered blob needs no upload: {other:?}"),
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_finished_before_a_restart_is_still_adopted_by_its_device() {
    bounded(async {
        let master = Master::start().await;
        master.factory.provider.push(text_round("ok"));
        let device = device_key();
        let mut client =
            Client::paired_with_key(&master, WireCodec::Postcard, device.clone()).await;
        let session = session(&master, &mut client).await;
        let blob = upload(&mut client, session, long_text(20 * 1024).as_bytes()).await;
        drop(client);
        let master = master.restart().await;
        let mut client = Client::boot(
            &master,
            device,
            hello(master.runtime.master_id(), WireCodec::Postcard),
        )
        .await
        .welcome();
        match client.request(blob_turn(session, &blob, key())).await {
            ServerBody::Enqueued(_) => {}
            other => panic!("not adopted after the restart: {other:?}"),
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_devices_upload_or_an_unknown_digest_is_not_adopted() {
    bounded(async {
        let master = Master::start().await;
        let mut owner = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut owner).await;
        let blob = upload(&mut owner, session, long_text(4 * 1024).as_bytes()).await;
        let mut other = Client::paired(&master, WireCodec::Postcard).await;
        let refused = error(other.request(blob_turn(session, &blob, key())).await);
        assert_eq!(
            refused.detail().unwrap(),
            Some(ErrorDetail::NotFound {
                entity: NotFoundEntity::BLOB
            })
        );
        let unknown = BlobRefW {
            digest: WireDigest::from_bytes([1; 32]),
            ..blob
        };
        let refused = error(owner.request(blob_turn(session, &unknown, key())).await);
        assert_eq!(
            refused.detail().unwrap(),
            Some(ErrorDetail::NotFound {
                entity: NotFoundEntity::BLOB
            })
        );
        master.stop().await;
    })
    .await;
}
