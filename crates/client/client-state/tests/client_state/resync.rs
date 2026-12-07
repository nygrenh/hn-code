//! Reducer negative paths: resync replaces state, deltas after a snapshot apply
//! once, a gap freezes rather than applying out-of-order text, and ids stay stable.

use hn_code_client_state::Effect;
use hn_code_client_state::view::{
    BlockKind as ViewBlockKind, BlockState, SessionChange, StreamState, TranscriptEntry,
};
use id_base::BlockId;
use protocol::{
    BlockDelta, BlockSnapshot, ClientBody, DeltaGap, ErrorDetail, FeedCursor, GapTarget, Page,
    ResetReason, ServerBody, SessionEvents, SessionListSnapshotPage, SubId,
    SubscriptionErrorReason, SubscriptionReset, WireError, WireEvent,
};

use crate::common::{
    Chain, FEED_SUB, Harness, OTHER_SESSION, SESSION, TEXT_BLOCK, THINKING_BLOCK, TURN,
    block_started, master, open_block_events, sends, session_changes, summary,
};

fn feed(harness: &mut Harness, sub: SubId, events: Vec<WireEvent>) -> Vec<Effect> {
    harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }))
}

fn delta(block: BlockId, seq: u32, text: &str) -> ServerBody {
    ServerBody::BlockDelta(BlockDelta {
        block_id: block,
        delta_seq: seq,
        text: text.to_owned(),
    })
}

fn snapshot(upto: u32, text: &str) -> ServerBody {
    ServerBody::BlockSnapshot(BlockSnapshot {
        turn_id: TURN,
        block_id: TEXT_BLOCK,
        block_kind: protocol::BlockKind::TEXT,
        upto_delta_seq: upto,
        omitted_prefix_bytes: 0,
        text: text.to_owned(),
    })
}

fn gap() -> ServerBody {
    ServerBody::DeltaGap(DeltaGap {
        target: GapTarget::Block(TEXT_BLOCK),
    })
}

fn open_text(harness: &Harness, block: BlockId) -> (String, StreamState) {
    let view = harness.session_view();
    match &view.turn(TURN).unwrap().block(block).unwrap().state {
        BlockState::Open(open) => (open.text.clone(), open.stream),
        other => panic!("open block, got {other:?}"),
    }
}

/// Ids of the turn's entries in order: `None` for the user message.
fn entry_ids(harness: &Harness) -> Vec<Option<BlockId>> {
    harness
        .session_view()
        .turn(TURN)
        .unwrap()
        .entries
        .iter()
        .map(|entry| match entry {
            TranscriptEntry::Block(block) => Some(block.id),
            _ => None,
        })
        .collect()
}

fn feed_snapshot(harness: &mut Harness, sub: SubId, sessions: Vec<protocol::SessionSummary>) {
    harness.push(
        sub,
        ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
            page: Page::Last,
            projects: Vec::new(),
            sessions,
            cursor: FeedCursor { seq: 5 },
        }),
    );
}

#[test]
fn catalog_resync_required_drops_rows_and_the_next_snapshot_replaces_them() {
    let mut harness = Harness::ready();
    feed_snapshot(
        &mut harness,
        FEED_SUB,
        vec![
            summary(SESSION, "gone", 1),
            summary(OTHER_SESSION, "kept", 2),
        ],
    );
    let effects = harness.push(
        FEED_SUB,
        ServerBody::SubscriptionReset(SubscriptionReset {
            reason: ResetReason::RESYNC_REQUIRED,
            resume_from: 5,
        }),
    );
    let list = harness.state.session_list(master()).unwrap();
    assert!(list.sessions.is_empty() && !list.loaded, "{list:?}");
    let frame = sends(&effects)
        .into_iter()
        .find(|frame| matches!(frame.body, ClientBody::SubscribeSessionList(_)))
        .expect("resubscribes");
    let ClientBody::SubscribeSessionList(subscribe) = &frame.body else {
        panic!("session list subscribe");
    };
    assert_eq!(subscribe.from, None, "a resync asks for a snapshot");
    let sub = frame.parts.sub;
    feed_snapshot(&mut harness, sub, vec![summary(OTHER_SESSION, "kept", 2)]);
    let list = harness.state.session_list(master()).unwrap();
    let titles: Vec<_> = list.sessions.iter().map(|row| row.title.as_str()).collect();
    assert_eq!(titles, ["kept"], "no stale row survives the resync");
}

#[test]
fn session_resync_after_cursor_mismatch_rebuilds_the_transcript_once() {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    let events = open_block_events(&mut chain);
    feed(&mut harness, sub, events.clone());
    harness.push(sub, delta(TEXT_BLOCK, 1, "before"));
    let ids_before = entry_ids(&harness);

    let effects = harness.push(
        sub,
        ServerBody::SubscriptionReset(SubscriptionReset {
            reason: ResetReason::RESYNC_REQUIRED,
            resume_from: 0,
        }),
    );
    let frame = sends(&effects)
        .into_iter()
        .find(|frame| matches!(frame.body, ClientBody::SubscribeSession(_)))
        .expect("resubscribes");
    let error = WireError::new(
        &ErrorDetail::SubscriptionError {
            reason: SubscriptionErrorReason::CURSOR_MISMATCH,
        },
        "cursor mismatch",
        None,
    )
    .unwrap();
    let effects = harness.reply(frame.parts.corr, ServerBody::WireError(error));
    assert!(
        session_changes(&effects)
            .iter()
            .any(|change| matches!(change, SessionChange::ProjectionReset))
    );
    assert!(harness.session_view().turns.is_empty(), "old state is gone");

    // The same chain replayed from the start: once, not appended to the old one.
    let sub = harness.answer_session_subscribe(&effects);
    feed(&mut harness, sub, events);
    let view = harness.session_view();
    assert_eq!(view.turns.len(), 1);
    assert_eq!(view.head_seq, 4);
    assert_eq!(entry_ids(&harness), ids_before, "ids survive the resync");
    let (text, _) = open_text(&harness, TEXT_BLOCK);
    assert_eq!(text, "", "pre-resync overlay text is not carried over");
}

#[test]
fn delta_after_a_snapshot_applies_exactly_once() {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    feed(&mut harness, sub, open_block_events(&mut chain));
    harness.push(sub, delta(TEXT_BLOCK, 1, "a"));
    harness.push(sub, snapshot(3, "abc"));
    let mut applied = 0;
    // The snapshot's own deltas, then the next one twice and an older one again.
    for (seq, text) in [(2, "b"), (3, "c"), (4, "d"), (4, "d"), (3, "c")] {
        let effects = harness.push(sub, delta(TEXT_BLOCK, seq, text));
        applied += session_changes(&effects)
            .iter()
            .filter(|change| matches!(change, SessionChange::BlockDelta { .. }))
            .count();
    }
    assert_eq!(applied, 1);
    assert_eq!(
        open_text(&harness, TEXT_BLOCK),
        (String::from("abcd"), StreamState::Live)
    );
}

#[test]
fn delta_gap_freezes_and_out_of_order_deltas_wait_for_the_snapshot() {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    feed(&mut harness, sub, open_block_events(&mut chain));
    harness.push(sub, delta(TEXT_BLOCK, 1, "a"));
    harness.push(sub, gap());
    // Neither a later nor the next-in-order delta is placed while frozen.
    for (seq, text) in [(5, "e"), (2, "b"), (3, "c")] {
        let effects = harness.push(sub, delta(TEXT_BLOCK, seq, text));
        assert!(session_changes(&effects).is_empty(), "applied {seq}");
    }
    assert_eq!(
        open_text(&harness, TEXT_BLOCK),
        (String::from("a"), StreamState::Frozen)
    );
    // A snapshot older than what was shown cannot thaw it.
    assert!(session_changes(&harness.push(sub, snapshot(0, ""))).is_empty());
    assert_eq!(open_text(&harness, TEXT_BLOCK).1, StreamState::Frozen);
    // The resync snapshot thaws it; only deltas past it apply.
    harness.push(sub, snapshot(5, "abcde"));
    harness.push(sub, delta(TEXT_BLOCK, 5, "e"));
    harness.push(sub, delta(TEXT_BLOCK, 6, "f"));
    assert_eq!(
        open_text(&harness, TEXT_BLOCK),
        (String::from("abcdef"), StreamState::Live)
    );
}

#[test]
fn gap_on_one_block_leaves_another_block_streaming() {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    let mut events = open_block_events(&mut chain);
    events.push(chain.event(block_started(
        THINKING_BLOCK,
        event_records::BlockKind::Thinking,
        1,
    )));
    feed(&mut harness, sub, events);
    harness.push(sub, gap());
    harness.push(sub, delta(THINKING_BLOCK, 1, "thought"));
    assert_eq!(
        open_text(&harness, THINKING_BLOCK),
        (String::from("thought"), StreamState::Live)
    );
    assert_eq!(open_text(&harness, TEXT_BLOCK).1, StreamState::Frozen);
}

#[test]
fn block_ids_and_order_stay_stable_as_blocks_are_added() {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    feed(&mut harness, sub, open_block_events(&mut chain));
    harness.push(sub, delta(TEXT_BLOCK, 1, "text"));
    let started = chain.event(block_started(
        THINKING_BLOCK,
        event_records::BlockKind::Thinking,
        1,
    ));
    feed(&mut harness, sub, vec![started]);
    assert_eq!(
        entry_ids(&harness),
        [None, Some(TEXT_BLOCK), Some(THINKING_BLOCK)]
    );
    // Lookups go by id, not position: the text block keeps its overlay.
    let view = harness.session_view();
    let turn = view.turn(TURN).unwrap();
    assert_eq!(turn.block(TEXT_BLOCK).unwrap().kind, ViewBlockKind::Text);
    assert_eq!(
        turn.block(THINKING_BLOCK).unwrap().kind,
        ViewBlockKind::Thinking
    );
    assert_eq!(open_text(&harness, TEXT_BLOCK).0, "text");
}
