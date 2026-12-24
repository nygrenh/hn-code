//! Every kind encodes and decodes through a JSON frame.
use hn_code_codec_json::JsonCodec;
use protocol::re_exports::*;
use protocol::*;

use crate::common::{all_bodies, decode};

fn parts() -> FrameHeaderParts {
    FrameHeaderParts {
        flags: FrameFlags::empty(),
        corr: Corr(7),
        sub: SubId(9),
    }
}

fn assert_round_trips(body: Body) {
    let kind = body.kind();
    let json_len = serde_json::to_vec(&body).expect("json").len();
    let frame = JsonCodec
        .encode(parts(), &body, MAX_BODY)
        .unwrap_or_else(|error| panic!("{kind:?} does not encode: {:?}", error.kind()));
    assert_eq!(frame.len(), HEADER_LEN + json_len);
    match decode(frame.as_slice(), body.direction()) {
        Decoded::Known {
            header,
            body: decoded,
        } => {
            assert_eq!(header.kind, kind);
            assert_eq!((header.corr, header.sub), (Corr(7), SubId(9)));
            assert_eq!(decoded, body);
        }
        other => panic!("{kind:?} did not round-trip: {other:?}"),
    }
}

#[test]
fn every_maximal_body_round_trips_except_postcard_sized_blob_chunks() {
    for body in all_bodies() {
        let chunks = [
            BlobChunk::KIND,
            PutBlobChunk::KIND,
            ToolArgs::KIND,
            ScratchChunk::KIND,
        ];
        if chunks.contains(&body.kind()) {
            // A 48 KiB chunk is postcard-only; JSON connections get 32 KiB (R-13).
            let error = JsonCodec
                .encode(parts(), &body, MAX_BODY)
                .expect_err("a 48 KiB chunk exceeds the JSON frame");
            assert!(matches!(error.kind(), ErrorKind::Oversize { .. }));
            continue;
        }
        assert_round_trips(body);
    }
}

#[test]
fn blob_chunks_at_the_json_limit_round_trip() {
    assert_round_trips(
        ServerBody::from(BlobChunk {
            digest: WireDigest::from_bytes([0xFF; 32]),
            offset: u64::MAX,
            total_size: u64::MAX,
            data: WireBytes::new(vec![0xFF; MAX_BLOB_CHUNK_JSON]),
            end: End::Eof,
        })
        .into(),
    );
    assert_round_trips(
        ClientBody::from(PutBlobChunk {
            upload_id: UploadId::from_bytes([0xFF; 16]),
            offset: u64::MAX,
            data: WireBytes::new(vec![0xFF; MAX_BLOB_CHUNK_JSON]),
        })
        .into(),
    );
    assert_round_trips(
        ServerBody::from(ToolArgs {
            of: ToolArgsOf::Approval(ApprovalId::from_bytes([0xFF; 16])),
            digest: WireDigest::from_bytes([0xFF; 32]),
            offset: u64::MAX - MAX_BLOB_CHUNK_JSON as u64,
            total_size: u64::MAX,
            data: WireBytes::new(vec![0xFF; MAX_BLOB_CHUNK_JSON]),
        })
        .into(),
    );
    assert_round_trips(
        ServerBody::from(ScratchChunk {
            offset: u64::MAX,
            total_size: u64::MAX,
            stamp: WireDigest::from_bytes([0xFF; 32]),
            data: WireBytes::new(vec![0xFF; MAX_BLOB_CHUNK_JSON]),
            end: End::Eof,
        })
        .into(),
    );
}

#[test]
fn encode_respects_a_smaller_negotiated_max_body() {
    let body = Body::from(ClientBody::from(Ping { nonce: u64::MAX }));
    let len = serde_json::to_vec(&body).expect("json").len();
    JsonCodec
        .encode(parts(), &body, len)
        .expect("fits at the limit");
    let error = JsonCodec
        .encode(parts(), &body, len - 1)
        .expect_err("one byte over");
    assert_eq!(
        error.kind(),
        ErrorKind::Oversize {
            limit: len - 1,
            actual: len
        }
    );
}
