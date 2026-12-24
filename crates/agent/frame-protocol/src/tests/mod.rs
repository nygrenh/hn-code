use crate::prelude::*;

use std::time::{Duration, Instant};

mod file;

fn frame(sequence: u64, phase: Phase, message: Message) -> Envelope {
    Envelope {
        script_id: ScriptId([7; 16]),
        sequence: Sequence(sequence),
        phase,
        message,
    }
}

#[test]
fn round_trip_and_reject_trailing_bytes() {
    let frame = frame(0, Phase::Check, Message::ComputeReady);
    let mut encoded = encode(&frame).expect("encode");
    assert_eq!(decode(&encoded).expect("decode"), frame);
    encoded.push(0);
    assert_eq!(decode(&encoded).unwrap_err().kind(), ErrorKind::Truncated);
}

#[test]
fn rejects_oversized_length_before_body_allocation() {
    assert_eq!(
        decode(&((MAX_FRAME_BYTES as u32 + 1).to_be_bytes()))
            .unwrap_err()
            .kind(),
        ErrorKind::TooLarge
    );
}

#[test]
fn rejects_unsorted_ids_and_invalid_utf8() {
    let blocked = frame(
        1,
        Phase::Compute,
        Message::Blocked {
            call_ids: vec![2, 1],
            await_range: SourceRange { start: 0, end: 1 },
        },
    );
    assert_eq!(
        encode(&blocked).unwrap_err().kind(),
        ErrorKind::InvalidEncoding
    );
    let print = frame(
        1,
        Phase::Compute,
        Message::Print {
            bytes: vec![255],
            final_value: false,
        },
    );
    assert_eq!(encode(&print).unwrap_err().kind(), ErrorKind::InvalidChunk);
}

#[test]
fn transfer_requires_order_exact_length_and_final_marker() {
    let mut rx = TransferReceiver::default();
    let deadline = Instant::now() + Duration::from_secs(5);
    rx.begin(3, TransferKind::Source, 5, 5, deadline)
        .expect("begin");
    assert_eq!(
        rx.push(3, 1, b"abcde", true).unwrap_err().kind(),
        ErrorKind::InvalidChunk
    );
    assert_eq!(rx.reserved_bytes(), 0);
    rx.begin(3, TransferKind::Source, 5, 5, deadline)
        .expect("begin");
    assert_eq!(rx.push(3, 0, b"ab", false).expect("push"), None);
    assert_eq!(
        rx.push(3, 2, b"cde", true).expect("push"),
        Some((TransferKind::Source, b"abcde".to_vec()))
    );
    assert!(rx.begin(3, TransferKind::Source, 5, 4, deadline).is_err());
    assert!(
        rx.begin(3, TransferKind::Source, 5, 5, Instant::now())
            .is_err()
    );
}

#[test]
fn a_source_of_the_largest_size_transfers_in_chunks_and_one_byte_more_is_refused() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut rx = TransferReceiver::default();
    let source = vec![b'x'; MAX_SOURCE_BYTES];
    rx.begin(
        1,
        TransferKind::Source,
        source.len(),
        source.len(),
        deadline,
    )
    .expect("begin");
    let chunks: Vec<_> = source.chunks(MAX_CHUNK_BYTES).collect();
    let mut done = None;
    for (index, chunk) in chunks.iter().enumerate() {
        let last = index + 1 == chunks.len();
        done = rx
            .push(1, index * MAX_CHUNK_BYTES, chunk, last)
            .expect("push");
    }
    assert!(done == Some((TransferKind::Source, source)));
    let over = MAX_SOURCE_BYTES + 1;
    assert!(
        rx.begin(2, TransferKind::Source, over, over, deadline)
            .is_err()
    );
}

#[test]
fn invalid_hello_closes_conversation() {
    let mut conversation = Conversation::new(ScriptId([7; 16]), "build".to_owned());
    let hello = frame(
        0,
        Phase::Launch,
        Message::Hello {
            protocol: PROTOCOL_VERSION,
            build_id: "stale".to_owned(),
        },
    );
    assert!(conversation.accept(Endpoint::Master, &hello).is_err());
    assert!(conversation.is_closed());
}

#[test]
fn value_roundtrip_and_depth_limit() {
    let value = Value::Map(vec![
        ("b".into(), Value::Integer(1)),
        ("a".into(), Value::List(vec![Value::Bool(true)])),
    ]);
    let bytes = postcard::to_allocvec(&value).expect("encode");
    assert_eq!(
        postcard::from_bytes::<Value>(&bytes).expect("decode"),
        value
    );
    let mut deep = Value::None;
    for _ in 0..65 {
        deep = Value::List(vec![deep]);
    }
    postcard::to_allocvec(&deep).expect_err("depth");
    postcard::to_allocvec(&Value::FloatBits(f64::NAN.to_bits())).expect_err("nan");
}

/// Whoever builds a value can tell beforehand whether it is too large to send.
#[test]
fn a_value_is_sent_up_to_the_token_limit() {
    let row = Value::Map(vec![("a".into(), Value::None)]);
    assert_eq!(row.tokens(), 3);
    let whole = Value::List(vec![Value::None; MAX_VALUE_TOKENS - 1]);
    assert_eq!(whole.tokens(), MAX_VALUE_TOKENS);
    let bytes = postcard::to_allocvec(&whole).expect("at the limit");
    assert_eq!(
        postcard::from_bytes::<Value>(&bytes).expect("decode"),
        whole
    );
    let over = Value::List(vec![Value::None; MAX_VALUE_TOKENS]);
    postcard::to_allocvec(&over).expect_err("over the limit");
}

#[test]
fn hostile_flat_value_depth_and_count() {
    // Postcard sequence of list tokens, each containing exactly one child.
    let mut bytes = vec![66];
    for _ in 0..65 {
        bytes.extend_from_slice(&[5, 1]);
    }
    bytes.push(0);
    postcard::from_bytes::<Value>(&bytes).expect_err("hostile depth");
    postcard::from_bytes::<Value>(&[1, 5, 127]).expect_err("hostile list count");
}

#[test]
fn catalog_and_transferred_message_are_bounded_and_typed() {
    let catalog = Catalog {
        names: vec!["read_file".into()],
        stubs: "def read_file(): ...".into(),
    };
    let encoded = encode_catalog(&catalog, MAX_FRAME_BYTES).expect("catalog");
    assert_eq!(
        decode_catalog(&encoded, MAX_FRAME_BYTES).expect("decode"),
        catalog
    );
    let invalid = Catalog {
        names: vec!["await".into()],
        stubs: String::new(),
    };
    encode_catalog(&invalid, MAX_FRAME_BYTES).expect_err("keyword");
    let message = Message::Call {
        call_id: 0,
        name: "read_file".into(),
        args: vec![0; MAX_FRAME_BYTES + 1],
        site: CallSite::Awaited,
        range: SourceRange { start: 0, end: 4 },
    };
    let encoded =
        encode_message(TransferKind::Args, &message, MAX_TEXT_BYTES).expect("logical message");
    assert_eq!(
        decode_message(TransferKind::Args, &encoded, MAX_TEXT_BYTES).expect("decode"),
        message
    );
    decode_message(TransferKind::State, &encoded, MAX_TEXT_BYTES).expect_err("kind");
    SourceRange { start: 1, end: 2 }
        .validate_source("é")
        .expect_err("utf8 boundary");
}

fn launched() -> Conversation {
    let mut conversation = Conversation::new(ScriptId([7; 16]), "build".to_owned());
    let messages = [
        (
            Endpoint::Master,
            0,
            Message::Hello {
                protocol: PROTOCOL_VERSION,
                build_id: "build".to_owned(),
            },
        ),
        (
            Endpoint::Helper,
            0,
            Message::HelloAck {
                protocol: PROTOCOL_VERSION,
                build_id: "build".to_owned(),
            },
        ),
        (
            Endpoint::Master,
            1,
            Message::Run {
                source_bytes: 3,
                catalog_bytes: 1,
                max_output_bytes: MAX_PRINT_BYTES,
                files: None,
            },
        ),
        (
            Endpoint::Master,
            2,
            Message::TransferStart {
                transfer_id: 1,
                kind: TransferKind::Source,
                total_bytes: 3,
            },
        ),
        (
            Endpoint::Master,
            3,
            Message::TransferChunk {
                transfer_id: 1,
                offset: 0,
                bytes: b"abc".to_vec(),
                final_chunk: true,
            },
        ),
        (Endpoint::Helper, 1, Message::TransferAck { transfer_id: 1 }),
        (
            Endpoint::Master,
            4,
            Message::TransferStart {
                transfer_id: 2,
                kind: TransferKind::Catalog,
                total_bytes: 1,
            },
        ),
        (
            Endpoint::Master,
            5,
            Message::TransferChunk {
                transfer_id: 2,
                offset: 0,
                bytes: vec![0],
                final_chunk: true,
            },
        ),
        (Endpoint::Helper, 2, Message::TransferAck { transfer_id: 2 }),
        (Endpoint::Helper, 3, Message::StartupAck),
    ];
    for (sender, sequence, message) in messages {
        conversation
            .accept(sender, &frame(sequence, Phase::Launch, message))
            .expect("launch");
    }
    conversation
        .accept(
            Endpoint::Helper,
            &frame(4, Phase::Check, Message::ComputeReady),
        )
        .expect("ready");
    conversation
        .accept(
            Endpoint::Master,
            &frame(6, Phase::Check, Message::ComputeStart { lease_ms: 100 }),
        )
        .expect("start");
    conversation
}

#[test]
fn rejects_unknown_call_results_and_late_frames() {
    let mut conversation = launched();
    let call = Message::Call {
        call_id: 3,
        name: "read_file".into(),
        args: vec![],
        site: CallSite::Awaited,
        range: SourceRange { start: 0, end: 3 },
    };
    conversation
        .accept(Endpoint::Helper, &frame(5, Phase::Compute, call))
        .expect("call");
    conversation
        .accept(
            Endpoint::Helper,
            &frame(
                6,
                Phase::Compute,
                Message::Blocked {
                    call_ids: vec![3],
                    await_range: SourceRange { start: 0, end: 3 },
                },
            ),
        )
        .expect("blocked");
    let wrong = Message::Results {
        items: vec![CallResult {
            call_id: 4,
            result: Ok(Value::None),
        }],
    };
    conversation
        .accept(Endpoint::Master, &frame(7, Phase::Suspension, wrong))
        .expect_err("unknown result");
    assert!(conversation.is_closed());
    let late = Message::Results {
        items: vec![CallResult {
            call_id: 3,
            result: Ok(Value::None),
        }],
    };
    conversation
        .accept(Endpoint::Master, &frame(8, Phase::End, late))
        .expect_err("late frame");
}

#[test]
fn rejects_wrong_transfer_reference() {
    let mut conversation = launched();
    conversation
        .accept(
            Endpoint::Helper,
            &frame(
                5,
                Phase::Compute,
                Message::TransferStart {
                    transfer_id: 10,
                    kind: TransferKind::Args,
                    total_bytes: 1,
                },
            ),
        )
        .expect("transfer");
    conversation
        .accept(
            Endpoint::Helper,
            &frame(
                6,
                Phase::Compute,
                Message::TransferChunk {
                    transfer_id: 10,
                    offset: 0,
                    bytes: vec![0],
                    final_chunk: true,
                },
            ),
        )
        .expect("chunk");
    conversation
        .accept(
            Endpoint::Master,
            &frame(7, Phase::Compute, Message::TransferAck { transfer_id: 10 }),
        )
        .expect("ack");
    let call = Message::Call {
        call_id: 1,
        name: "read_file".into(),
        args: vec![],
        site: CallSite::Unproven,
        range: SourceRange { start: 0, end: 3 },
    };
    let wrong = frame(
        7,
        Phase::Compute,
        Message::Transferred {
            transfer_id: 11,
            kind: TransferKind::Args,
        },
    );
    conversation
        .accept_transferred(Endpoint::Helper, &wrong, call)
        .expect_err("wrong transfer id");
    assert!(conversation.is_closed());
}

#[test]
fn full_native_capture_fits_logical_transfer() {
    let message = Message::Results {
        items: vec![CallResult {
            call_id: 0,
            result: Ok(Value::Map(vec![(
                "output".into(),
                Value::String("x".repeat(16 * 1024 * 1024)),
            )])),
        }],
    };
    let bytes = encode_message(TransferKind::Result, &message, MAX_TEXT_BYTES)
        .expect("encode full capture");
    assert!(bytes.len() > MAX_FRAME_BYTES);
    assert_eq!(
        decode_message(TransferKind::Result, &bytes, MAX_TEXT_BYTES).expect("decode full capture"),
        message
    );
}
