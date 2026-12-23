//! The calls panel: which script it shows, its reads and its keys.
use crate::prelude::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use client_state::re_exports::{BlobDigest, EventHash, ToolCallId, ToolOrigin, ToolSubject};
use client_state::view::{
    BlobChunkView, BlobRefView, ContentView, Effects, IntentFailure, IntentId, IntentReply,
    IntentStatus, ReadRequest, ScriptPageView, ScriptRowView, SessionView, ToolCallView,
    ToolStatus, TranscriptEntry,
};
use tui_inline::{CallsAction, CallsPanel, ComposerKey};

use super::history::terminal;
use super::transcript::{TURN, running, tool_call, view, with_tool};
use crate::tui::calls::{Calls, SourceStep, neighbour};
use crate::tui::render::{RenderMsg, Shown, UiEvent, apply};

fn id(n: u8) -> ToolCallId {
    ToolCallId::from_bytes([n; 16])
}

fn script(n: u8) -> ToolCallView {
    let mut call = tool_call(false);
    call.id = id(n);
    call.tool = String::from("run_script");
    call.approval = None;
    call.args = ContentView::Inline(format!(r##"{{"code": "# Number {n}\nrun()"}}"##));
    call
}

/// Two scripts with a plain call between them.
fn session() -> SessionView {
    let view = with_tool(view(&[], running()), script(1));
    with_tool(with_tool(view, tool_call(false)), script(3))
}

fn row(ordinal: u32) -> ScriptRowView {
    let args = format!(r#"{{"path":"file_{ordinal}.rs"}}"#);
    ScriptRowView {
        call_id: ToolCallId::from_bytes([100; 16]),
        turn_id: TURN,
        round: 1,
        origin: ToolOrigin::Script {
            parent: id(3),
            ordinal,
            line_hint: None,
        },
        tool: String::from("read_file"),
        subject: ToolSubject::Refusal,
        args_digest: BlobDigest::of(args.as_bytes()),
        args_size: args.len() as u64,
        args_preview: args,
        args: None,
        started: true,
        status: Some(ToolStatus::Ok),
        exit_code: None,
        duration_ms: Some(20),
        partial_effects: Effects::None,
        capture: None,
        output: None,
        diff: None,
        summary: None,
        child_digest: None,
        requested_seq: 10,
    }
}

fn page(rows: u32) -> IntentStatus {
    IntentStatus::Completed(IntentReply::Children(ScriptPageView {
        head_seq: 40,
        head_hash: EventHash::from_bytes([1; 32]),
        total: rows,
        rows: (0..rows).map(row).collect(),
        next: None,
    }))
}

fn drawn(calls: &Calls, view: &SessionView) -> String {
    let rows = calls.panel(view).unwrap().layout(90, 20);
    let rows: Vec<_> = rows.iter().map(|row| row.text().to_owned()).collect();
    rows.join("\n")
}

#[test]
fn the_panel_starts_at_the_newest_script_and_walks_to_its_neighbours() {
    let view = session();
    assert_eq!(neighbour(&view, None, false), Some(id(3)));
    assert_eq!(neighbour(&view, Some(id(3)), false), Some(id(1)));
    assert_eq!(neighbour(&view, Some(id(1)), true), Some(id(3)));
    assert_eq!(neighbour(&view, Some(id(3)), true), None);
    assert_eq!(neighbour(&view, Some(id(1)), false), None);
}

#[test]
fn a_page_is_read_once_kept_while_it_refreshes_and_shown_a_window_at_a_time() {
    let mut view = session();
    let mut calls = Calls::new(view.session, id(3));
    let start = Instant::now();
    assert!(matches!(
        calls.due(&view, start),
        Some(ReadRequest::ReadChildren { parent, cursor: None, .. }) if parent == id(3)
    ));
    calls.sent(Some(IntentId::new(4)));
    assert!(calls.due(&view, start).is_none(), "one read at a time");
    assert!(drawn(&calls, &view).contains("reading the calls"));
    assert!(!calls.observe(IntentId::new(5), &page(12)), "another's");
    assert!(calls.observe(IntentId::new(4), &page(12)));
    let shown = drawn(&calls, &view);
    assert!(shown.contains("Number 3") && shown.contains("calls 1–8 of 12"));
    assert!(shown.contains("file_7.rs") && !shown.contains("file_8.rs"));
    calls.later();
    assert!(calls.due(&view, start).is_none(), "the page is held");
    assert!(drawn(&calls, &view).contains("calls 9–12 of 12"));
    calls.earlier();
    let later = start + Duration::from_secs(5);
    assert!(calls.due(&view, later).is_none(), "nothing new to read");
    let turn = Arc::make_mut(&mut view.turns[0]);
    for entry in &mut turn.entries {
        if let TranscriptEntry::Tool(call) = entry {
            call.child_summary.admitted = 13;
        }
    }
    assert!(calls.due(&view, later).is_some(), "the script called more");
    calls.sent(Some(IntentId::new(6)));
    assert!(drawn(&calls, &view).contains("calls 1–8 of 12"));
    calls.observe(
        IntentId::new(6),
        &IntentStatus::Failed(IntentFailure::Timeout),
    );
    assert!(drawn(&calls, &view).contains("could not be refreshed"));
    assert!(
        calls.due(&view, later).is_none(),
        "a failure waits for the user"
    );
    calls.reload();
    assert!(calls.due(&view, later).is_some());
}

#[test]
fn a_long_source_prints_only_once_it_is_whole_and_checked() {
    let args = r##"{"code": "# Long\nawait tools.search()"}"##;
    let mut call = script(3);
    call.args = ContentView::Blob {
        blob: BlobRefView {
            digest: BlobDigest::of(args.as_bytes()),
            size: args.len() as u64,
            media_type: String::from("application/json"),
        },
        preview: String::from(r##"{"code": "# Lo"##),
    };
    let view = with_tool(view(&[], running()), call);
    let mut calls = Calls::new(view.session, id(3));
    let chunk = |offset: usize, data: &str| {
        IntentStatus::Completed(IntentReply::BlobChunk(BlobChunkView {
            digest: BlobDigest::of(args.as_bytes()),
            offset: offset as u64,
            total_size: args.len() as u64,
            data: data.as_bytes().to_vec(),
            last: offset + data.len() == args.len(),
        }))
    };
    let (head, tail) = args.split_at(20);
    let start = |calls: &mut Calls| {
        let step = calls.print(&view, view.session, Some(20));
        assert!(matches!(step, Some(SourceStep::Read(_))), "{step:?}");
        calls.source_sent(Some(IntentId::new(1)));
    };
    start(&mut calls);
    assert!(calls.print(&view, view.session, Some(20)).is_none());
    let step = calls.observe_source(IntentId::new(1), &chunk(0, head));
    assert!(matches!(
        step,
        Some(SourceStep::Read(ReadRequest::ReadBlob { offset: 20, .. }))
    ));
    calls.source_sent(Some(IntentId::new(2)));
    let (middle, end) = tail.split_at(tail.len().min(20));
    let mut step = calls.observe_source(IntentId::new(2), &chunk(20, middle));
    if !end.is_empty() {
        calls.source_sent(Some(IntentId::new(3)));
        step = calls.observe_source(IntentId::new(3), &chunk(40, end));
    }
    assert!(
        matches!(&step, Some(SourceStep::Print(text)) if text == "# Long\nawait tools.search()"),
        "{step:?}"
    );
    start(&mut calls);
    let failed = IntentStatus::Failed(IntentFailure::ConnectionLost);
    let step = calls.observe_source(IntentId::new(1), &failed);
    assert!(matches!(step, Some(SourceStep::Unavailable)));
    start(&mut calls);
}

#[test]
fn the_open_panel_takes_the_keys_and_esc_closes_it_instead_of_stopping() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    let mut send = |message| apply(&mut terminal, &mut shown, message).unwrap();
    assert!(send(RenderMsg::Calls(Some(CallsPanel::new("calls")))).is_none());
    for (key, action) in [
        (ComposerKey::Down, CallsAction::Later),
        (ComposerKey::Char('h'), CallsAction::PreviousScript),
        (ComposerKey::Char('s'), CallsAction::PrintSource),
    ] {
        let event = send(RenderMsg::Key(key));
        assert!(matches!(event, Some(UiEvent::Calls(got)) if got == action));
    }
    assert!(send(RenderMsg::Key(ComposerKey::Char('x'))).is_none());
    let closed = send(RenderMsg::Escape);
    assert!(matches!(closed, Some(UiEvent::Calls(CallsAction::Close))));
    send(RenderMsg::Calls(None));
    assert!(matches!(send(RenderMsg::Escape), Some(UiEvent::Stop)));
}
