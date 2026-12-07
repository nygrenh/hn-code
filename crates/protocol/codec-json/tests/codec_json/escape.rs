//! S4 R-13/R-14: frame fit is checked on the encoded JSON bytes.
use hn_code_codec_json::JsonCodec;
use proptest::prelude::*;
use protocol::re_exports::*;
use protocol::*;

use crate::common::client;
use crate::samples::blob_ref;

fn turn(content: MessageContent) -> Body {
    ClientBody::from(EnqueueTurn {
        session_id: SessionId::from_bytes([1; 16]),
        idempotency_key: IdempotencyKey::from_bytes([2; 16]),
        item: TurnItem {
            content,
            attachments: Vec::new(),
            overrides: TurnOverrides::default(),
            delivery: Delivery::NextTurn,
        },
    })
    .into()
}

fn inline(markdown: String) -> Body {
    turn(MessageContent::Inline { markdown })
}

fn snapshot(text: String) -> Body {
    ServerBody::from(BlockSnapshot {
        turn_id: TurnId::from_bytes([1; 16]),
        block_id: BlockId::from_bytes([2; 16]),
        block_kind: BlockKind::TEXT,
        upto_delta_seq: u32::MAX,
        omitted_prefix_bytes: u64::MAX,
        text,
    })
    .into()
}

fn chunk(len: usize) -> Body {
    ServerBody::from(BlobChunk {
        digest: WireDigest::from_bytes([0xFF; 32]),
        offset: u64::MAX,
        total_size: u64::MAX,
        data: WireBytes::new(vec![0xFF; len]),
        end: End::More,
    })
    .into()
}

fn encode(body: &Body) -> Result<FrameBytes, Error> {
    JsonCodec.encode(FrameHeaderParts::default(), body, MAX_BODY)
}

#[test]
fn escape_heavy_inline_text_within_bounds_fails_with_oversize() {
    let body = inline("\u{1}".repeat(MAX_INLINE_TEXT));
    body.validate().expect("within decoded bounds");
    let error = encode(&body).expect_err("json escaping exceeds the frame");
    assert!(
        matches!(
            error.kind(),
            ErrorKind::Oversize { limit: MAX_BODY, actual } if actual > MAX_BODY
        ),
        "{:?}",
        error.kind()
    );
}

#[test]
fn escape_heavy_text_sent_as_a_blob_reference_fits() {
    let body = turn(MessageContent::Blob {
        blob: blob_ref(),
        preview: "\u{1}".repeat(64),
    });
    let frame = encode(&body).expect("blob reference fits");
    assert!(matches!(client(frame.as_slice()), Decoded::Known { .. }));
}

#[test]
fn snapshot_tail_trimmed_by_encoded_size_fits_and_round_trips() {
    let text = "\u{1}".repeat(MAX_SNAPSHOT_TEXT);
    encode(&snapshot(text.clone())).expect_err("untrimmed snapshot is oversize");
    let empty = serde_json::to_vec(&snapshot(String::new())).expect("json");
    let tail = json_fit_suffix(&text, MAX_BODY - (empty.len() - 2));
    assert!(!tail.is_empty());
    let body = snapshot(tail.to_owned());
    let frame = encode(&body).expect("trimmed snapshot fits");
    assert!(frame.len() <= HEADER_LEN + MAX_BODY);
    let decoded = crate::common::decode(frame.as_slice(), Direction::ServerToClient);
    assert_eq!(
        decoded,
        Decoded::Known {
            header: split_frame(frame.as_slice()).expect("header").0,
            body: snapshot(tail.to_owned()),
        }
    );
}

#[test]
fn json_blob_chunk_limit_fits_but_the_postcard_limit_does_not() {
    encode(&chunk(MAX_BLOB_CHUNK_JSON)).expect("32 KiB chunk fits in json");
    let error = encode(&chunk(MAX_BLOB_CHUNK_POSTCARD)).expect_err("48 KiB chunk does not");
    assert!(matches!(error.kind(), ErrorKind::Oversize { .. }));
    assert_eq!(
        LimitsW::paired(WireCodec::Json, DEFAULT_IDLE_MS).max_blob_chunk as usize,
        MAX_BLOB_CHUNK_JSON
    );
}

proptest! {
    #[test]
    fn inline_text_either_round_trips_or_is_oversize_never_a_broken_frame(
        markdown in prop::collection::vec(
            prop_oneof![Just('\u{1}'), Just('"'), Just('\\'), Just('a'), Just('漢'), any::<char>()],
            0..MAX_INLINE_TEXT / 4,
        ).prop_map(|chars| chars.into_iter().collect::<String>()),
        repeat in 1_usize..8,
    ) {
        let mut text = markdown.repeat(repeat);
        while text.len() > MAX_INLINE_TEXT {
            text.pop();
        }
        let body = inline(text.clone());
        match encode(&body) {
            Ok(frame) => {
                prop_assert!(frame.len() <= HEADER_LEN + MAX_BODY);
                prop_assert_eq!(
                    client(frame.as_slice()),
                    Decoded::Known {
                        header: split_frame(frame.as_slice()).expect("header").0,
                        body: inline(text),
                    }
                );
            }
            Err(error) => {
                prop_assert!(json_string_len(&text) > MAX_BODY - 200);
                let is_oversize = matches!(error.kind(), ErrorKind::Oversize { .. });
                prop_assert!(is_oversize);
            }
        }
    }
}
