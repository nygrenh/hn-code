//! `LiveSink`: output decoding at delta boundaries and argument records.
use crate::prelude::*;

use client_state::re_exports::{ItemId, ToolCallId};
use client_state::view::{OutputSource, OutputStream, SessionChange};
use serde_json::Value;

use crate::plain::LiveSink;

const ITEM: ItemId = ItemId::from_bytes([7; 16]);

fn output(offset: u64, restarted: bool, data: &[u8]) -> SessionChange {
    SessionChange::Output {
        source: OutputSource::WorkspaceAction(ITEM),
        stream: OutputStream::Stderr,
        restarted,
        offset,
        data: data.to_vec(),
    }
}

fn fields(record: Option<Value>) -> (u64, u64, bool, String) {
    let record = record.expect("a record");
    assert_eq!(record["type"], "output");
    assert_eq!(record["stream"], "stderr");
    assert_eq!(record["item"], ITEM.to_string());
    (
        record["offset"].as_u64().unwrap_or(u64::MAX),
        record["len"].as_u64().unwrap_or(u64::MAX),
        record["gap"].as_bool().unwrap_or_default(),
        record["text"].as_str().unwrap_or_default().to_owned(),
    )
}

#[test]
fn four_byte_character_split_over_three_deltas_prints_once_complete() {
    let mut sink = LiveSink::new();
    let crab = "🦀".as_bytes();
    assert_eq!(
        fields(sink.record(&output(0, false, &[b'a', crab[0]]))),
        (0, 1, false, String::from("a"))
    );
    assert!(sink.record(&output(2, false, &crab[1..2])).is_none());
    assert_eq!(
        fields(sink.record(&output(3, false, &crab[2..]))),
        (1, 4, false, String::from("🦀"))
    );
}

#[test]
fn invalid_bytes_become_replacement_characters_and_keep_byte_offsets() {
    let mut sink = LiveSink::new();
    assert_eq!(
        fields(sink.record(&output(0, false, b"ok\xff!"))),
        (0, 4, false, String::from("ok\u{fffd}!"))
    );
}

#[test]
fn restart_drops_a_held_partial_character_and_marks_the_gap() {
    let mut sink = LiveSink::new();
    sink.record(&output(0, false, b"x\xe2\x82"));
    assert_eq!(
        fields(sink.record(&output(50, true, b"tail"))),
        (50, 4, true, String::from("tail"))
    );
}

#[test]
fn argument_text_and_gaps_become_their_own_records() {
    let mut sink = LiveSink::new();
    let call = ToolCallId::from_bytes([9; 16]);
    let record = sink
        .record(&SessionChange::ToolArgs {
            call,
            gap: true,
            json: String::from("{\"a\""),
        })
        .expect("an args record");
    assert_eq!(record["type"], "tool_args_delta");
    assert_eq!(record["tool_call"], call.to_string());
    assert_eq!(record["gap"], true);
    assert_eq!(record["text"], "{\"a\"");
    let gap = sink
        .record(&SessionChange::ToolArgsGap { call })
        .expect("a gap record");
    assert_eq!(gap["type"], "tool_args_gap");
    assert!(sink.record(&SessionChange::Metadata).is_none());
}
