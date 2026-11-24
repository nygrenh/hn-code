//! Blob chunk bounds per codec, and `ReadBlob` scoped to the session's own references.

use std::path::PathBuf;

use blobs::{BlobStore, PutExpect};
use blobs_fs::{FileBlobStore, FsLimits};
use id_base::{SessionId, UploadId};
use integrity_base::BlobDigest;
use protocol::{
    Body, ClientBody, Codec, Corr, End, ErrorCode, ErrorDetail, FrameFlags, FrameHeader,
    FrameHeaderParts, HEADER_LEN, Kind, MAX_BLOB_CHUNK_JSON, MAX_BLOB_CHUNK_POSTCARD, MAX_BODY,
    NotFoundEntity, Present, PutBlobBegin, PutBlobChunk, ReadBlob, ServerBody, SubId, WireBytes,
    WireCodec, WireDigest,
};

use crate::{
    carry::referenced_blob,
    client::{Client, error},
    fixture::{Master, bounded},
    key, session,
};

const CORR: u32 = 4_000;

fn read_blob(session: SessionId, digest: WireDigest, len: usize) -> ClientBody {
    ClientBody::ReadBlob(ReadBlob {
        session_id: session,
        digest,
        offset: 0,
        len: u32::try_from(len).unwrap(),
    })
}

fn put_chunk(upload: UploadId, len: usize) -> ClientBody {
    ClientBody::PutBlobChunk(PutBlobChunk {
        upload_id: upload,
        offset: 0,
        data: WireBytes::new(vec![b'a'; len]),
    })
}

fn begin(session: SessionId, bytes: &[u8]) -> ClientBody {
    ClientBody::PutBlobBegin(PutBlobBegin {
        session_id: session,
        size: bytes.len() as u64,
        digest: WireDigest::from_bytes(BlobDigest::of(bytes).into_bytes()),
        media_type: String::from("text/markdown"),
        name: None,
        idempotency_key: key(),
    })
}

/// The postcard body of `body`, which the client codec only encodes within bounds.
fn postcard_body(body: ClientBody) -> Vec<u8> {
    let frame = codec_postcard::PostcardCodec
        .encode(FrameHeaderParts::default(), &Body::Client(body), MAX_BODY)
        .unwrap()
        .into_vec();
    frame[HEADER_LEN..].to_vec()
}

fn raw_frame(kind: Kind, corr: u32, body: &[u8]) -> Vec<u8> {
    let header = FrameHeader {
        flags: FrameFlags::empty(),
        kind,
        corr: Corr(corr),
        sub: SubId(0),
        len: u32::try_from(body.len()).unwrap(),
    };
    let mut frame = header.to_bytes().to_vec();
    frame.extend_from_slice(body);
    frame
}

/// A postcard `ReadBlob` whose trailing `len` varint is one over the postcard bound.
fn oversize_postcard_read(session: SessionId) -> Vec<u8> {
    let mut body = postcard_body(read_blob(session, WireDigest::from_bytes([1; 32]), 1));
    assert_eq!(body.pop(), Some(1), "len is the last field");
    // 49_153 = MAX_BLOB_CHUNK_POSTCARD + 1 as a varint.
    assert_eq!(MAX_BLOB_CHUNK_POSTCARD + 1, 49_153);
    body.extend_from_slice(&[0x81, 0x80, 0x03]);
    body
}

/// A postcard `PutBlobChunk` whose trailing data is one byte over the postcard bound.
fn oversize_postcard_chunk(upload: UploadId) -> Vec<u8> {
    let mut body = postcard_body(put_chunk(upload, MAX_BLOB_CHUNK_POSTCARD));
    let prefix = body.len() - MAX_BLOB_CHUNK_POSTCARD - 3;
    assert_eq!(
        body[prefix..prefix + 3],
        [0x80, 0x80, 0x03],
        "data length varint"
    );
    body[prefix] = 0x81;
    body.push(b'a');
    body
}

fn invalid_request(body: ServerBody) {
    let refused = error(body);
    assert_eq!(refused.code, ErrorCode::INVALID_REQUEST);
    assert!(matches!(
        refused.detail().unwrap(),
        Some(ErrorDetail::InvalidRequest { .. })
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chunk_or_read_range_over_the_codec_chunk_bound_is_invalid_request_in_both_codecs() {
    bounded(async {
        let master = Master::start().await;
        for codec in [WireCodec::Json, WireCodec::Postcard] {
            let max = match codec {
                WireCodec::Postcard => MAX_BLOB_CHUNK_POSTCARD,
                WireCodec::Json => MAX_BLOB_CHUNK_JSON,
            };
            let mut client = Client::paired(&master, codec).await;
            let session = session(&master, &mut client).await;
            let bytes = vec![b'a'; 2 * max];
            let upload = match client.request(begin(session, &bytes)).await {
                ServerBody::PutBlobReady(ready) => ready.upload_id,
                other => panic!("not ready: {other:?}"),
            };
            let digest = WireDigest::from_bytes([1; 32]);
            let (chunk_over, read_over) = match codec {
                WireCodec::Postcard => {
                    client
                        .send_plain(raw_frame(
                            Kind::PUT_BLOB_CHUNK,
                            CORR,
                            &oversize_postcard_chunk(upload),
                        ))
                        .await;
                    client
                        .send_plain(raw_frame(
                            Kind::READ_BLOB,
                            CORR + 1,
                            &oversize_postcard_read(session),
                        ))
                        .await;
                    (
                        client.reply(Corr(CORR)).await,
                        client.reply(Corr(CORR + 1)).await,
                    )
                }
                WireCodec::Json => {
                    // Within the postcard bound, so only the negotiated JSON bound refuses it.
                    let chunk = client.send(put_chunk(upload, max + 1), SubId(0)).await;
                    let read = client
                        .send(read_blob(session, digest, max + 1), SubId(0))
                        .await;
                    (client.reply(chunk).await, client.reply(read).await)
                }
            };
            invalid_request(chunk_over);
            invalid_request(read_over);
            // Exactly the bound is accepted.
            match client.request(put_chunk(upload, max)).await {
                ServerBody::PutBlobAck(ack) => assert_eq!(ack.received, max as u64),
                other => panic!("a chunk at the bound was refused: {other:?}"),
            }
            assert_eq!(
                error(client.request(read_blob(session, digest, max)).await).code,
                ErrorCode::NOT_FOUND
            );
        }
        master.stop().await;
    })
    .await;
}

async fn read_all(client: &mut Client, session: SessionId, digest: WireDigest) -> Vec<u8> {
    let mut data = Vec::new();
    loop {
        let read = ClientBody::ReadBlob(ReadBlob {
            session_id: session,
            digest,
            offset: data.len() as u64,
            len: 16 * 1024,
        });
        match client.request(read).await {
            ServerBody::BlobChunk(chunk) => {
                data.extend_from_slice(chunk.data.as_slice());
                if chunk.end == End::Eof {
                    return data;
                }
            }
            other => panic!("not read: {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn read_blob_of_a_digest_referenced_only_by_another_session_is_not_found() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (owner, digest) = referenced_blob(&master, &mut client).await;
        let bytes = read_all(&mut client, owner, digest).await;
        let other = session(&master, &mut client).await;
        let not_found = |body: ServerBody| {
            assert_eq!(
                error(body).detail().unwrap(),
                Some(ErrorDetail::NotFound {
                    entity: NotFoundEntity::BLOB
                })
            );
        };
        not_found(client.request(crate::carry::read(other, digest)).await);
        // Even with the same bytes stored in the other session, no record references them.
        let dir = master.data.join("sessions").join(other.to_string());
        let source: PathBuf = dir.join("copy.txt");
        std::fs::write(&source, &bytes).unwrap();
        let store = FileBlobStore::new(dir, master.pool.clone(), FsLimits::DEFAULT).unwrap();
        let stored = store
            .put_file(source, PutExpect::up_to(bytes.len() as u64))
            .await
            .unwrap();
        assert_eq!(stored.digest().into_bytes(), digest.into_bytes());
        not_found(client.request(crate::carry::read(other, digest)).await);
        // An upload to the other session is not short-circuited by the foreign reference.
        match client.request(begin(other, &bytes)).await {
            ServerBody::PutBlobReady(ready) => assert_eq!(ready.already_present, Present::No),
            other => panic!("not ready: {other:?}"),
        }
        assert!(matches!(
            client.request(crate::carry::read(owner, digest)).await,
            ServerBody::BlobChunk(_)
        ));
        master.stop().await;
    })
    .await;
}
