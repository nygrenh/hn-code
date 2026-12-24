use crate::prelude::*;

use std::io::Cursor;

use frame_protocol::{
    self as frame, CallResult, Catalog, Envelope, FilesStart, Message, Phase, ScriptId, Sequence,
    TerminalStatus, TransferKind, Value,
};

mod files;

const SCRIPT_ID: ScriptId = ScriptId([7; 16]);
const STUB: &str = "from typing import TypedDict\nclass _Tools:\n    async def read_file(self, *, path: str) -> str: ...\n    async def write(self, *, path: str, content: str) -> str: ...\ntools: _Tools\ndef load(key: str, /) -> object: ...\n";

fn frame_bytes(sequence: u64, phase: Phase, message: Message, input: &mut Vec<u8>) {
    input.extend(
        frame::encode(&Envelope {
            script_id: SCRIPT_ID,
            sequence: Sequence(sequence),
            phase,
            message,
        })
        .expect("fixture frame"),
    );
}

fn input(source: &str, files: Option<FilesStart>, responses: Vec<(Phase, Message)>) -> Vec<u8> {
    let catalog = frame::encode_catalog(
        &Catalog {
            names: vec!["read_file".into(), "write".into()],
            stubs: STUB.into(),
        },
        frame::MAX_TEXT_BYTES,
    )
    .expect("catalog");
    let mut input = Vec::new();
    let launch = [
        Message::Hello {
            protocol: frame::PROTOCOL_VERSION,
            build_id: frame::BUILD_ID.into(),
        },
        Message::Run {
            source_bytes: source.len() as u32,
            catalog_bytes: catalog.len() as u32,
            max_output_bytes: frame::MAX_PRINT_BYTES,
            files,
        },
        Message::TransferStart {
            transfer_id: 0,
            kind: TransferKind::Source,
            total_bytes: source.len() as u32,
        },
        Message::TransferChunk {
            transfer_id: 0,
            offset: 0,
            bytes: source.as_bytes().to_vec(),
            final_chunk: true,
        },
        Message::TransferStart {
            transfer_id: 1,
            kind: TransferKind::Catalog,
            total_bytes: catalog.len() as u32,
        },
        Message::TransferChunk {
            transfer_id: 1,
            offset: 0,
            bytes: catalog,
            final_chunk: true,
        },
    ];
    let mut sequence = 0;
    for message in launch {
        frame_bytes(sequence, Phase::Launch, message, &mut input);
        sequence += 1;
    }
    frame_bytes(
        sequence,
        Phase::Check,
        Message::ComputeStart { lease_ms: 1000 },
        &mut input,
    );
    sequence += 1;
    for (phase, message) in responses {
        frame_bytes(sequence, phase, message, &mut input);
        sequence += 1;
    }
    frame_bytes(sequence, Phase::End, Message::TerminalAck, &mut input);
    input
}

fn run(source: &str, responses: Vec<(Phase, Message)>) -> Vec<Message> {
    let input = input(source, None, responses);
    let (ending, messages) = served(input);
    ending.expect("serve");
    messages
}

/// Serves `input` and returns how that ended with what the helper sent.
fn served(input: Vec<u8>) -> (Result<(), Error>, Vec<Message>) {
    std::thread::Builder::new()
        .stack_size(super::STACK)
        .spawn(move || {
            let mut bytes = Vec::new();
            let ending = super::serve(Cursor::new(input), &mut bytes);
            let mut stream = Cursor::new(bytes);
            let mut messages = Vec::new();
            while stream.position() < stream.get_ref().len() as u64 {
                messages.push(
                    frame::read_frame(&mut stream)
                        .expect("helper frame")
                        .message,
                );
            }
            (ending, messages)
        })
        .expect("test thread")
        .join()
        .expect("test join")
}

#[test]
fn checked_script_prints_and_returns() {
    let messages = run("print('hello')\n42", Vec::new());
    assert!(messages.iter().any(|message| matches!(message, Message::Print { bytes, final_value: false } if bytes == b"hello\n")));
    assert!(messages.iter().any(
        |message| matches!(message, Message::Print { bytes, final_value: true } if bytes == b"42")
    ));
    assert!(matches!(
        messages.last(),
        Some(Message::Terminal {
            status: TerminalStatus::Ok,
            ..
        })
    ));
}

#[test]
fn direct_await_submits_then_waits_for_result() {
    let messages = run(
        "await tools.read_file(path='a')",
        vec![
            (
                Phase::Suspension,
                Message::Results {
                    items: vec![CallResult {
                        call_id: 0,
                        result: Ok(Value::String("content".into())),
                    }],
                },
            ),
            (Phase::Suspension, Message::Resume),
        ],
    );
    assert!(messages.iter().any(|message| matches!(
        message,
        Message::Call {
            call_id: 0,
            site: CallSite::Awaited,
            ..
        }
    )));
    assert!(
        messages.iter().any(
            |message| matches!(message, Message::Blocked { call_ids, .. } if call_ids == &[0])
        )
    );
    assert!(messages.iter().any(|message| matches!(message, Message::Print { bytes, final_value: true } if bytes == b"content")));
    assert!(matches!(
        messages.last(),
        Some(Message::Terminal {
            status: TerminalStatus::Ok,
            ..
        })
    ));
}
