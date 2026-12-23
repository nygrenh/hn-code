//! The work a script card costs, whatever number of calls it has in flight.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{BlobDigest, EventHash, SessionId, ToolCallId};
use client_state::view::{
    ChildCursor, IntentReply, Q, ReadRequest, ScriptPageView, ScriptRowView, ToolCallView,
};

use super::work::SMALL;
use super::{Rig, WIDTH, Work, measured};
use crate::app::{CommandId, Message};
use crate::approvals::{MAX_SHOWN, allow_id};
use crate::conversation::keys::{RowId, RowKey};
use crate::conversation::prepared::{MAX_RUNNING, ScriptFacts};
use crate::conversation::script::{PAGE_ROWS, ScriptMsg};
use crate::demo::Spec;
use crate::tests::live::Recorder;

/// A script with `children` calls in flight, after its first frame.
fn gather(children: u32) -> Rig {
    let mut rig = Rig::new(Spec { children, ..SMALL });
    rig.app.sink = Some(Arc::new(Recorder::default()));
    rig.app.setup.finished = true;
    let work = rig.rebuild(WIDTH);
    assert_eq!(work.counts.prepared_misses, 0);
    rig
}

fn script(rig: &Rig) -> (Q<SessionId>, ToolCallView) {
    let session = rig.app.active.expect("stress session");
    let view = rig.app.model.transcript(session).expect("transcript");
    let mut calls = view.turns.iter().flat_map(|turn| turn.tool_calls());
    let call = calls.find(|call| call.tool == "run_script");
    (session, call.expect("a script").clone())
}

/// Scrolls so the script's cards are on screen, then rebuilds.
fn at_cards(rig: &mut Rig) -> Work {
    let task = rig.app.run_command(CommandId::NextApproval);
    rig.show(WIDTH, |harness| {
        super::frame(harness, &[]);
        harness.apply(task);
        super::frame(harness, &[]);
    });
    rig.rebuild(WIDTH)
}

#[test]
fn a_gather_builds_the_same_card_for_fifty_and_five_hundred_calls() {
    let [fifty, many] = [50, 500].map(|children| {
        let work = at_cards(&mut gather(children));
        assert_eq!(work.counts.rebuilds, 1);
        assert_eq!(work.counts.prepared_misses, 0);
        assert_eq!(work.counts.markdown_parses, 0);
        (
            work.counts.rows_built,
            work.counts.approval_cards,
            work.counts.script_rows,
        )
    });
    assert_eq!(fifty, many);
    // The model's own waiting call has a card too.
    assert_eq!(fifty.1, MAX_SHOWN as u64 + 1);
    assert_eq!(fifty.2, MAX_RUNNING as u64);
}

#[test]
fn an_unchanged_gather_shapes_nothing() {
    let mut rig = gather(50);
    at_cards(&mut rig);
    let work = rig.rebuild(WIDTH);
    assert_eq!(work.shaped, Vec::<String>::new());
}

#[test]
fn moving_to_the_next_call_builds_no_more_cards() {
    let mut rig = gather(50);
    let before = at_cards(&mut rig).counts.approval_cards;
    for _ in 0..6 {
        let after = at_cards(&mut rig).counts.approval_cards;
        assert!(after <= before, "{after} > {before}");
    }
    let focused = rig.app.approvals.focused().expect("a focused call");
    let ids = rig.show(WIDTH, |harness| {
        super::frame(harness, &[]);
        harness.measure().focused
    });
    let id = iced::advanced::widget::Id::from(allow_id(focused));
    assert!(ids.contains(&id), "the keyboard is on its Allow once");
}

#[test]
fn a_streamed_delta_lists_the_calls_off_the_view() {
    let mut rig = gather(50);
    at_cards(&mut rig);
    rig.stream(" more");
    let work = rig.rebuild(WIDTH);
    assert_eq!(work.counts.prepared_misses, 0);
    assert_eq!(work.counts.approval_cards, MAX_SHOWN as u64 + 1);
}

fn page(call: &ToolCallView, rows: u32) -> ScriptPageView<ChildCursor> {
    let row = |n: u32| ScriptRowView {
        call_id: ToolCallId::from_bytes([u8::try_from(n % 251).unwrap_or(0); 16]),
        turn_id: client_state::re_exports::TurnId::from_bytes([1; 16]),
        round: 1,
        origin: client_state::re_exports::ToolOrigin::Script {
            parent: call.id,
            ordinal: n,
            line_hint: None,
        },
        tool: "run_command".into(),
        subject: call.subject.clone(),
        args_digest: BlobDigest::of(b"{}"),
        args_size: 2,
        args_preview: format!(r#"{{"command":"né {n}"}}"#),
        args: None,
        started: true,
        status: Some(client_state::view::ToolStatus::Ok),
        exit_code: Some(0),
        duration_ms: Some(5),
        partial_effects: client_state::view::Effects::None,
        capture: None,
        output: None,
        diff: None,
        summary: None,
        child_digest: None,
        requested_seq: u64::from(n) + 1,
    };
    ScriptPageView {
        head_seq: 900,
        head_hash: EventHash::from_bytes([1; 32]),
        total: rows,
        rows: (0..rows).map(row).collect(),
        next: None,
    }
}

#[test]
fn an_open_history_draws_a_bounded_page() {
    let [short, long] = [60, 240].map(|rows| {
        let mut rig = gather(50);
        let (session, call) = script(&rig);
        let key = (session, call.id);
        rig.update(Message::ToggleRow(RowKey {
            session,
            row: RowId::Tool(call.id),
        }));
        let request = rig.app.scripts.history(key).expect("open").request();
        let reply = IntentReply::Children(page(&call, rows));
        Arc::make_mut(&mut rig.app.model).set_read(request, Ok(reply));
        let first = at_cards(&mut rig).counts.script_rows;
        rig.update(Message::Script(ScriptMsg::Older(key)));
        assert_eq!(at_cards(&mut rig).counts.script_rows, first);
        first
    });
    assert_eq!(short, long);
    assert_eq!(short, (PAGE_ROWS + MAX_RUNNING) as u64);
}
