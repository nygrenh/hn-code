//! Property tests of block assembly and chain verification.

use event_records::BlockKind;
use hn_code_client_state::view::{BlockState, ClientEvent, ProjectionState, StreamState};
use proptest::prelude::*;
use protocol::{
    BlockDelta, BlockSnapshot, DeltaGap, GapTarget, ServerBody, SessionEvents, WireBytes, WireEvent,
};

use crate::common::{
    Chain, Harness, SESSION, TEXT_BLOCK, TURN, block_started, events, master, open_block_events,
    turn_started, user_message,
};

fn streaming() -> (Harness, protocol::SubId) {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    let events = open_block_events(&mut chain);
    harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }));
    (harness, sub)
}

fn delta(seq: u32, text: String) -> ServerBody {
    ServerBody::BlockDelta(BlockDelta {
        block_id: TEXT_BLOCK,
        delta_seq: seq,
        text,
    })
}

fn open_text(harness: &Harness) -> (String, StreamState) {
    let view = harness.session_view();
    let block = view.turn(TURN).unwrap().block(TEXT_BLOCK).unwrap();
    let BlockState::Open(open) = &block.state else {
        panic!("open block");
    };
    (open.text.clone(), open.stream)
}

/// A chain of `len` records after genesis, with no dangling references.
fn valid_chain(len: usize) -> (Vec<WireEvent>, usize) {
    let mut chain = Chain::new(SESSION);
    let mut stream = vec![
        chain.genesis(master()),
        chain.event(turn_started(TURN, None, None)),
    ];
    for index in 0..len {
        stream.push(chain.event(user_message(TURN, &format!("message {index}"))));
    }
    stream.push(chain.event(block_started(TEXT_BLOCK, BlockKind::Text, 0)));
    let total = stream.len();
    (stream, total)
}

proptest! {
    /// Any coalescing of the deltas, past a snapshot at any point, gives the full tail.
    #[test]
    fn block_assembly_equals_the_concatenated_text(
        chunks in prop::collection::vec("[a-zé]{0,8}", 1..24),
        snapshot_at in 0_usize..24,
        groups in prop::collection::vec(1_usize..4, 1..24),
    ) {
        let (mut harness, sub) = streaming();
        let snapshot_at = snapshot_at.min(chunks.len());
        let prefix: String = chunks.iter().take(snapshot_at).cloned().collect();
        if snapshot_at > 0 {
            harness.push(sub, ServerBody::BlockSnapshot(BlockSnapshot {
                turn_id: TURN,
                block_id: TEXT_BLOCK,
                block_kind: protocol::BlockKind::TEXT,
                upto_delta_seq: u32::try_from(snapshot_at).unwrap(),
                omitted_prefix_bytes: 0,
                text: prefix,
            }));
        }
        let mut seq = snapshot_at;
        let mut sizes = groups.iter().copied().cycle();
        while seq < chunks.len() {
            let size = sizes.next().unwrap().min(chunks.len() - seq);
            let text: String = chunks[seq..seq + size].concat();
            seq += size;
            // A coalesced delta names the last delta it includes.
            harness.push(sub, delta(u32::try_from(seq).unwrap(), text));
        }
        let (text, stream) = open_text(&harness);
        prop_assert_eq!(text, chunks.concat());
        prop_assert_eq!(stream, StreamState::Live);
    }

    /// Frozen text never changes, and a snapshot always restores the stream.
    #[test]
    fn delta_gap_holds_the_text_until_the_snapshot(
        before in "[a-z]{0,16}",
        lost in prop::collection::vec("[a-z]{1,8}", 0..8),
        tail in "[a-z]{0,16}",
    ) {
        let (mut harness, sub) = streaming();
        harness.push(sub, delta(1, before.clone()));
        harness.push(sub, ServerBody::DeltaGap(DeltaGap { target: GapTarget::Block(TEXT_BLOCK) }));
        for (offset, text) in lost.iter().enumerate() {
            harness.push(sub, delta(2 + u32::try_from(offset).unwrap(), text.clone()));
        }
        let frozen = open_text(&harness);
        prop_assert_eq!(frozen, (before, StreamState::Frozen));
        harness.push(sub, ServerBody::BlockSnapshot(BlockSnapshot {
            turn_id: TURN,
            block_id: TEXT_BLOCK,
            block_kind: protocol::BlockKind::TEXT,
            upto_delta_seq: 100,
            omitted_prefix_bytes: 0,
            text: tail.clone(),
        }));
        prop_assert_eq!(open_text(&harness), (tail, StreamState::Live));
    }

    /// Batching does not change what a verified chain projects to.
    #[test]
    fn projection_is_independent_of_batching(
        len in 0_usize..12,
        cuts in prop::collection::vec(1_usize..5, 1..8),
    ) {
        let (stream, total) = valid_chain(len);
        let mut all_at_once = Harness::ready();
        let sub_a = all_at_once.open_session();
        all_at_once.push(sub_a, ServerBody::SessionEvents(SessionEvents { events: stream.clone() }));

        let mut batched = Harness::ready();
        let sub_b = batched.open_session();
        let mut sizes = cuts.iter().copied().cycle();
        let mut rest = stream.as_slice();
        while !rest.is_empty() {
            let size = sizes.next().unwrap().min(rest.len());
            let (head, tail) = rest.split_at(size);
            batched.push(sub_b, ServerBody::SessionEvents(SessionEvents { events: head.to_vec() }));
            rest = tail;
        }
        let (left, right) = (all_at_once.session_view(), batched.session_view());
        prop_assert_eq!(left.head_seq, u64::try_from(total).unwrap());
        prop_assert_eq!(left.turns, right.turns);
        prop_assert_eq!(left.active_path, right.active_path);
    }

    /// Flipping any bit of any record fails verification, and the head stays put.
    #[test]
    fn any_flipped_bit_fails_verification(
        len in 0_usize..6,
        record_pick in any::<prop::sample::Index>(),
        byte_pick in any::<prop::sample::Index>(),
        bit in 0_u8..8,
    ) {
        let (mut stream, _) = valid_chain(len);
        let target = record_pick.index(stream.len());
        let mut bytes = stream[target].record.as_slice().to_vec();
        let at = byte_pick.index(bytes.len());
        bytes[at] ^= 1 << bit;
        stream[target].record = WireBytes::new(bytes);

        let mut harness = Harness::ready();
        let sub = harness.open_session();
        let effects = harness.push(sub, ServerBody::SessionEvents(SessionEvents { events: stream }));
        let failed = events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::IntegrityFailed { .. }));
        prop_assert!(failed);
        let view = harness.session_view();
        prop_assert_eq!(view.head_seq, u64::try_from(target).unwrap());
        prop_assert!(matches!(view.projection, ProjectionState::IntegrityFailed(_)));
    }
}
