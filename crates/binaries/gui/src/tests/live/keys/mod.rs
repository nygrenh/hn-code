//! Stable row keys: ids, not positions, and qualified by master.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{BlockId, MasterId, ToolCallId};
use client_state::view::{
    BlockKind, BlockState, BlockView, ContentView, Q, TranscriptEntry, TurnView,
};

use crate::app::Message;
use crate::conversation::keys::{RowId, RowKey, row_keys};
use crate::conversation::tool::tail_lines;

use super::connected;

fn running_turn(app: &crate::app::App) -> TurnView {
    let session = app.active.unwrap();
    let view = app.model.transcript(session).unwrap();
    view.active_turns().last().unwrap().clone()
}

fn text_block(n: u8, ordinal: u32) -> TranscriptEntry {
    TranscriptEntry::Block(BlockView {
        id: BlockId::from_bytes([n; 16]),
        kind: BlockKind::Text,
        round: 2,
        ordinal,
        state: BlockState::Completed {
            content: ContentView::Inline("later".into()),
            partial: false,
        },
    })
}

#[test]
fn row_keys_survive_inserts_before_and_after_them() {
    let (app, _recorder) = connected();
    let session = app.active.unwrap();
    let mut turn = running_turn(&app);
    let before = row_keys(session, &turn);
    let mut tool = turn.tool_calls().next().cloned().unwrap();
    tool.id = ToolCallId::from_bytes([0xab; 16]);
    turn.entries
        .insert(0, TranscriptEntry::Tool(Box::new(tool)));
    turn.entries.push(text_block(0xcd, 9));
    let after = row_keys(session, &turn);
    assert_eq!(after.len(), before.len() + 2);
    assert_eq!(&after[1..=before.len()], before.as_slice());
    assert_eq!(
        after[0].row,
        RowId::Tool(ToolCallId::from_bytes([0xab; 16]))
    );
}

#[test]
fn expanded_rows_follow_their_id_after_an_insert() {
    let (mut app, _recorder) = connected();
    let session = app.active.unwrap();
    let turn = running_turn(&app);
    let tool = turn.tool_calls().next().unwrap().id;
    let key = RowKey {
        session,
        row: RowId::Tool(tool),
    };
    drop(app.update(Message::ToggleRow(key)));
    let mut model = (*app.model).clone();
    let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
    let last = Arc::make_mut(view.turns.last_mut().unwrap());
    last.entries.insert(0, text_block(0xef, 0));
    drop(app.update(Message::Snapshot(Arc::new(model))));
    let turn = running_turn(&app);
    let keys = row_keys(session, &turn);
    let at = keys.iter().position(|k| *k == key).unwrap();
    assert!(at > 0, "the tool row moved down");
    assert!(app.toggled.contains(&keys[at]));
    assert!(!app.toggled.contains(&keys[0]));
    drop(app.view());
    drop(app.update(Message::ToggleRow(key)));
    assert!(app.toggled.is_empty());
}

#[test]
fn opening_a_row_stops_following_the_end() {
    let (mut app, _recorder) = connected();
    let session = app.active.unwrap();
    let tool = running_turn(&app).tool_calls().next().unwrap().id;
    app.scroll.jump_to_end();
    let key = RowKey {
        session,
        row: RowId::Tool(tool),
    };
    drop(app.update(Message::ToggleRow(key)));
    assert!(!app.scroll.follow());
}

#[test]
fn the_same_block_id_on_two_masters_gets_distinct_keys() {
    let (app, _recorder) = connected();
    let session = app.active.unwrap();
    let other = Q::new(MasterId::from_bytes([9; 32]), *session.id());
    let block = RowId::Block(BlockId::from_bytes([1; 16]));
    let here = RowKey {
        session,
        row: block,
    };
    let there = RowKey {
        session: other,
        row: block,
    };
    assert_ne!(here, there);
}

#[test]
fn live_output_tail_keeps_the_last_lines_and_decodes_lossily() {
    assert_eq!(tail_lines(b"a\nb\nc\nd\n", 2), "c\nd");
    assert_eq!(tail_lines(b"one", 5), "one");
    assert_eq!(tail_lines(b"", 5), "");
    assert_eq!(tail_lines(b"ok \xff\n", 1), "ok \u{fffd}");
}
