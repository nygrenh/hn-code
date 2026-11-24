//! Open-block buffers: chunking to the wire bound and bounded snapshot tails.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::re_exports::{BlockId, BlockKind, TurnId};

use crate::live::{Live, LiveMsg, MAX_DELTA_BYTES, chunks};

#[test]
fn chunks_split_on_char_boundaries_within_the_delta_bound() {
    let text = "é".repeat(MAX_DELTA_BYTES);
    let parts: Vec<&str> = chunks(&text, MAX_DELTA_BYTES).collect();
    assert!(parts.iter().all(|part| part.len() <= MAX_DELTA_BYTES));
    assert_eq!(parts.concat(), text);
}

#[test]
fn long_delta_is_published_in_numbered_chunks_and_snapshot_keeps_a_bounded_tail() {
    let live = Live::new(64);
    let block = BlockId::from_bytes([1; 16]);
    live.open(block, TurnId::from_bytes([2; 16]), BlockKind::Text);
    let (_, mut receiver) = live.subscribe();
    let text = "a".repeat(100 * 1024);
    live.delta(block, &text);
    let mut seqs = Vec::new();
    while let Ok(LiveMsg::Delta { seq, text, .. }) = receiver.try_recv() {
        assert!(text.len() <= MAX_DELTA_BYTES);
        seqs.push(seq);
    }
    assert_eq!(seqs, (1..=13).collect::<Vec<u32>>());
    let snapshots = live.snapshots_of([block].into_iter());
    let snapshot = snapshots.first().expect("open block");
    assert_eq!(snapshot.text.len(), 24 * 1024);
    assert_eq!(snapshot.omitted_prefix_bytes, 76 * 1024);
    assert_eq!(snapshot.upto_delta_seq, 13);
    let partial = live.partial(block).expect("nothing lost");
    assert_eq!(partial.written, 0);
    assert_eq!(partial.rest, text, "the spill still waits for the actor");
}

#[test]
fn text_beyond_the_buffer_spills_in_order_and_the_partial_resumes_after_it() {
    let live = Live::new(64);
    let block = BlockId::from_bytes([1; 16]);
    live.open(block, TurnId::from_bytes([2; 16]), BlockKind::Text);
    let text: String = (0..100 * 1024_u32)
        .filter_map(|at| char::from_digit(at % 36, 36))
        .collect();
    live.delta(block, &text);
    let spills = live.take_spills();
    let [(spilled_block, spilled)] = &spills[..] else {
        panic!("one block spilled: {spills:?}");
    };
    assert_eq!(*spilled_block, block);
    assert_eq!(spilled.len(), 36 * 1024);
    let partial = live.partial(block).expect("nothing lost");
    assert_eq!(partial.written, 36 * 1024);
    assert_eq!(format!("{spilled}{}", partial.rest), text);
    assert!(live.take_spills().is_empty(), "a spill is taken once");
}

#[test]
fn an_unwritten_spill_beyond_its_bound_or_a_failed_one_loses_the_prefix() {
    let live = Live::new(8);
    let block = BlockId::from_bytes([1; 16]);
    live.open(block, TurnId::from_bytes([2; 16]), BlockKind::Text);
    live.delta(block, &"x".repeat(2 * 1024 * 1024));
    assert_eq!(live.partial(block), None);
    assert!(live.take_spills().is_empty());

    let other = BlockId::from_bytes([4; 16]);
    live.open(other, TurnId::from_bytes([2; 16]), BlockKind::Text);
    live.delta(other, &"y".repeat(80 * 1024));
    live.spill_lost(other);
    assert_eq!(live.partial(other), None);
}

#[test]
fn deltas_of_a_block_that_is_not_open_are_dropped() {
    let live = Live::new(8);
    let (_, mut receiver) = live.subscribe();
    live.delta(BlockId::from_bytes([3; 16]), "late");
    receiver.try_recv().expect_err("nothing was published");
}
