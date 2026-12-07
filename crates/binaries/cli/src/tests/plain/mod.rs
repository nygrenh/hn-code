//! The plain and NDJSON sinks print each transcript unit exactly once.
use crate::prelude::*;

use client_state::view::TurnOutcome;

use super::transcript::{ITEM, streaming_steps};
use crate::plain::{JsonSink, PlainSink, finished_turn, only_item};

#[test]
fn plain_sink_prints_each_row_exactly_once_while_streaming() {
    let steps = streaming_steps();
    let mut sink = PlainSink::new();
    let mut printed = Vec::new();
    for step in &steps {
        printed.extend(sink.lines(Some(step)));
        // Repeating a view prints nothing new.
        assert!(sink.lines(Some(step)).is_empty());
    }
    let last = steps.last().unwrap();
    let whole = PlainSink::new().lines(Some(last));
    assert_eq!(printed, whole);
    for needle in [
        "› what is hn-code?",
        "hn-code is a coding",
        "agent that runs turns.",
        "More text.",
        "─ completed",
    ] {
        assert_eq!(
            printed.iter().filter(|line| line.contains(needle)).count(),
            1,
            "{needle} in {printed:?}"
        );
    }
    assert!(
        printed.iter().all(|line| !line.contains('\x1b')),
        "no control sequences: {printed:?}"
    );
}

#[test]
fn plain_sink_holds_streaming_rows_until_the_block_completes() {
    let steps = streaming_steps();
    let mut sink = PlainSink::new();
    let early: Vec<String> = steps
        .iter()
        .take(3)
        .flat_map(|step| sink.lines(Some(step)))
        .collect();
    assert!(
        early.iter().all(|line| !line.contains("hn-code is a")),
        "{early:?}"
    );
}

#[test]
fn json_sink_emits_each_unit_once_in_order() {
    let steps = streaming_steps();
    let mut sink = JsonSink::new();
    let mut records = Vec::new();
    for step in &steps {
        records.extend(sink.records(step));
        assert!(sink.records(step).is_empty());
    }
    let types: Vec<&str> = records
        .iter()
        .map(|record| record["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        [
            "turn_started",
            "user_message",
            "block",
            "block",
            "turn_finished"
        ]
    );
    assert_eq!(
        records[2]["text"],
        "hn-code is a coding\nagent that runs turns.\n"
    );
    assert_eq!(records[4]["outcome"], "completed");
    assert_eq!(records, JsonSink::new().records(steps.last().unwrap()));
}

#[test]
fn item_filter_keeps_only_the_turns_of_that_item() {
    let last = streaming_steps().pop().unwrap();
    assert_eq!(
        finished_turn(&last, ITEM).unwrap().1.outcome,
        TurnOutcome::Completed
    );
    let other = client_state::re_exports::ItemId::from_bytes([77; 16]);
    assert!(finished_turn(&last, other).is_none());
    assert!(only_item(&last, other).active_path.is_empty());
    assert_eq!(only_item(&last, ITEM).active_path, last.active_path);
}
