//! Staged uploads (`PutBlob*`): offsets, digest, resume, expiry, bounds, own reads.

use std::time::Duration;

use id_base::{IdempotencyKey, SessionId, UploadId};
use integrity_base::BlobDigest;
use protocol::{
    ArchiveSession, BusyScope, ClientBody, End, ErrorCode, ErrorDetail, NotFoundEntity,
    PreconditionCurrent, Present, PutBlobAbort, PutBlobBegin, PutBlobChunk, PutBlobFinish,
    ReadBlob, ServerBody, WireBytes, WireCodec, WireDigest,
};

use crate::{
    client::{Client, error},
    fixture::{Master, bounded},
    key, session,
};

/// Bytes per chunk, below both codecs' chunk bound.
const CHUNK: usize = 16 * 1024;

fn text(size: usize) -> Vec<u8> {
    (0..size)
        .map(|index| b"abcdefghijklmnopqrstuvwxyz \n"[index % 28])
        .collect()
}

fn begin(session: SessionId, bytes: &[u8], key: IdempotencyKey) -> ClientBody {
    ClientBody::PutBlobBegin(PutBlobBegin {
        session_id: session,
        size: bytes.len() as u64,
        digest: WireDigest::from_bytes(BlobDigest::of(bytes).into_bytes()),
        media_type: String::from("text/markdown"),
        name: None,
        idempotency_key: key,
    })
}

fn chunk(upload: UploadId, bytes: &[u8], offset: usize) -> ClientBody {
    let end = (offset + CHUNK).min(bytes.len());
    ClientBody::PutBlobChunk(PutBlobChunk {
        upload_id: upload,
        offset: offset as u64,
        data: WireBytes::new(bytes[offset..end].to_vec()),
    })
}

fn finish(upload: UploadId) -> ClientBody {
    ClientBody::PutBlobFinish(PutBlobFinish { upload_id: upload })
}

async fn ready(client: &mut Client, body: ClientBody) -> (UploadId, u64, Present) {
    match client.request(body).await {
        ServerBody::PutBlobReady(ready) => (ready.upload_id, ready.received, ready.already_present),
        other => panic!("not ready: {other:?}"),
    }
}

async fn send_all(client: &mut Client, upload: UploadId, bytes: &[u8], from: usize) {
    let mut offset = from;
    while offset < bytes.len() {
        match client.request(chunk(upload, bytes, offset)).await {
            ServerBody::PutBlobAck(ack) => {
                assert_eq!(ack.received, (offset + CHUNK).min(bytes.len()) as u64);
                offset = ack.received as usize;
            }
            other => panic!("chunk not acknowledged: {other:?}"),
        }
    }
}

fn precondition(body: ServerBody) -> PreconditionCurrent {
    let refused = error(body);
    assert_eq!(refused.code, ErrorCode::PRECONDITION_FAILED);
    match refused.detail().unwrap() {
        Some(ErrorDetail::PreconditionFailed { current }) => {
            PreconditionCurrent::from_open(&current).unwrap().unwrap()
        }
        other => panic!("expected a precondition, got {other:?}"),
    }
}

fn upload_not_found(body: ServerBody) {
    assert_eq!(
        error(body).detail().unwrap(),
        Some(ErrorDetail::NotFound {
            entity: NotFoundEntity::UPLOAD
        })
    );
}

/// Reads the whole blob back in chunks.
async fn read_back(client: &mut Client, session: SessionId, digest: WireDigest) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let read = ClientBody::ReadBlob(ReadBlob {
            session_id: session,
            digest,
            offset: bytes.len() as u64,
            len: CHUNK as u32,
        });
        match client.request(read).await {
            ServerBody::BlobChunk(chunk) => {
                bytes.extend_from_slice(chunk.data.as_slice());
                if chunk.end == End::Eof {
                    return bytes;
                }
            }
            other => panic!("not read: {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_150_kb_upload_is_stored_and_readable_by_its_uploader() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let session = session(&master, &mut client).await;
        let bytes = text(150 * 1024);
        let digest = WireDigest::from_bytes(BlobDigest::of(&bytes).into_bytes());
        let other = Client::paired(&master, WireCodec::Postcard).await;
        let (upload, received, present) = ready(&mut client, begin(session, &bytes, key())).await;
        assert_eq!((received, present), (0, Present::No));
        send_all(&mut client, upload, &bytes, 0).await;
        match client.request(finish(upload)).await {
            ServerBody::BlobStored(stored) => {
                assert_eq!(stored.blob.digest, digest);
                assert_eq!(stored.blob.size, bytes.len() as u64);
                assert_eq!(stored.blob.media_type, "text/markdown");
            }
            other => panic!("not stored: {other:?}"),
        }
        assert_eq!(read_back(&mut client, session, digest).await, bytes);
        // Another device cannot read an unreferenced upload: no probing oracle.
        let mut other = other;
        let probe = ClientBody::ReadBlob(ReadBlob {
            session_id: session,
            digest,
            offset: 0,
            len: 16,
        });
        assert_eq!(
            error(other.request(probe).await).detail().unwrap(),
            Some(ErrorDetail::NotFound {
                entity: NotFoundEntity::BLOB
            })
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chunk_at_the_wrong_offset_names_the_received_length_and_a_resend_is_acknowledged() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        let bytes = text(3 * CHUNK);
        let (upload, _, _) = ready(&mut client, begin(session, &bytes, key())).await;
        send_all(&mut client, upload, &bytes[..CHUNK], 0).await;
        assert_eq!(
            precondition(client.request(chunk(upload, &bytes, 2 * CHUNK)).await),
            PreconditionCurrent::UploadOffset(CHUNK as u64)
        );
        match client.request(chunk(upload, &bytes, 0)).await {
            ServerBody::PutBlobAck(ack) => assert_eq!(ack.received, CHUNK as u64),
            other => panic!("a resent chunk is acknowledged: {other:?}"),
        }
        assert_eq!(
            precondition(client.request(finish(upload)).await),
            PreconditionCurrent::Incomplete
        );
        upload_not_found(
            client
                .request(chunk(UploadId::random().unwrap(), &bytes, 0))
                .await,
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bytes_that_do_not_match_the_digest_are_discarded_at_finish() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        let declared = text(CHUNK);
        let mut sent = declared.clone();
        sent[0] = b'!';
        let (upload, _, _) = ready(&mut client, begin(session, &declared, key())).await;
        send_all(&mut client, upload, &sent, 0).await;
        assert_eq!(
            error(client.request(finish(upload)).await).code,
            ErrorCode::INVALID_REQUEST
        );
        upload_not_found(client.request(finish(upload)).await);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeated_begin_resumes_from_the_received_length_on_a_new_connection() {
    bounded(async {
        let master = Master::start().await;
        let device = crate::client::device_key();
        let mut client =
            Client::paired_with_key(&master, WireCodec::Postcard, device.clone()).await;
        let session = session(&master, &mut client).await;
        let bytes = text(3 * CHUNK);
        let upload_key = key();
        let (upload, _, _) = ready(&mut client, begin(session, &bytes, upload_key)).await;
        send_all(&mut client, upload, &bytes[..CHUNK], 0).await;
        drop(client);
        let mut again = Client::boot(
            &master,
            device,
            crate::client::hello(master.runtime.master_id(), WireCodec::Postcard),
        )
        .await
        .welcome();
        let (resumed, received, present) =
            ready(&mut again, begin(session, &bytes, upload_key)).await;
        assert_eq!(
            (resumed, received, present),
            (upload, CHUNK as u64, Present::No)
        );
        send_all(&mut again, upload, &bytes, CHUNK).await;
        assert!(matches!(
            again.request(finish(upload)).await,
            ServerBody::BlobStored(_)
        ));
        match again
            .request(ClientBody::PutBlobAbort(PutBlobAbort { upload_id: upload }))
            .await
        {
            ServerBody::PutBlobAborted(aborted) => assert_eq!(aborted.upload_id, upload),
            other => panic!("not aborted: {other:?}"),
        }
        upload_not_found(again.request(finish(upload)).await);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_upload_expires_and_is_then_unknown() {
    bounded(async {
        let master = Master::start_with(|parts| {
            parts.upload_ttl = Duration::from_millis(200);
        })
        .await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        let bytes = text(2 * CHUNK);
        let (upload, _, _) = ready(&mut client, begin(session, &bytes, key())).await;
        send_all(&mut client, upload, &bytes[..CHUNK], 0).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        upload_not_found(client.request(chunk(upload, &bytes, CHUNK)).await);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn staged_uploads_are_bounded_per_device_and_refused_for_archived_sessions() {
    bounded(async {
        let master = Master::start_with(|parts| {
            parts.max_staged_per_device = 1;
        })
        .await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        let first = text(CHUNK);
        let second = text(CHUNK + 1);
        let first_key = key();
        let (upload, _, _) = ready(&mut client, begin(session, &first, first_key)).await;
        let busy = error(client.request(begin(session, &second, key())).await);
        assert_eq!(
            busy.detail().unwrap(),
            Some(ErrorDetail::Busy {
                scope: BusyScope::STAGED_UPLOADS
            })
        );
        assert!(busy.retry_after_ms.is_some());
        let (resumed, _, _) = ready(&mut client, begin(session, &first, first_key)).await;
        assert_eq!(resumed, upload, "a resume is not a new upload");
        match client
            .request(ClientBody::ArchiveSession(ArchiveSession {
                session_id: session,
                idempotency_key: key(),
            }))
            .await
        {
            ServerBody::SessionUpdated(_) => {}
            other => panic!("not archived: {other:?}"),
        }
        assert_eq!(
            precondition(client.request(begin(session, &second, key())).await),
            PreconditionCurrent::Archived
        );
        master.stop().await;
    })
    .await;
}
