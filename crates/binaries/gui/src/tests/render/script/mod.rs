//! The script card on screen: running, open, failed, and with unread arguments.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{BlobDigest, EventHash, SessionId, ToolCallId, ToolOrigin, TurnId};
use client_state::view::{
    BlobRefView, ContentView, Effects, IntentReply, Q, ScriptPageView, ScriptRowView,
    ToolCallState, ToolCallView, ToolResultView, ToolStatus, TranscriptEntry,
};

use crate::app::{App, Appearance, CommandId, Message};

use crate::conversation::keys::{RowId, RowKey};
use crate::demo::{Spec, stress};
use crate::live::prepare::Preparer;
use crate::persist::UiState;
use crate::tests::live::Recorder;
use crate::theme::Pal;

use super::harness::{Harness, software_renderer, write_png};

const SPEC: Spec = Spec {
    turns: 1,
    code_lines: 1,
    table_rows: 1,
    output_lines: 1,
    children: 15,
};

fn app() -> App {
    let mut model = stress(SPEC).unwrap();
    // Only the script is of interest here.
    for view in model.transcripts.values_mut() {
        let view = Arc::make_mut(view);
        for turn in &mut view.turns {
            let turn = Arc::make_mut(turn);
            turn.entries.retain(
                |entry| !matches!(entry, TranscriptEntry::Tool(call) if call.tool != "run_script"),
            );
        }
        view.index_approvals();
    }
    model.prepared = Preparer::default().prepare(&model);
    let mut app = App::new(model, UiState::default(), true, None);
    app.setup.finished = true;
    app.sink = Some(Arc::new(Recorder::default()));
    app
}

/// Changes the script and its children, then prepares them as the feed does.
fn change(app: &mut App, change: impl Fn(&mut ToolCallView)) {
    let mut model = (*app.model).clone();
    for view in model.transcripts.values_mut() {
        let view = Arc::make_mut(view);
        for turn in &mut view.turns {
            let turn = Arc::make_mut(turn);
            for entry in &mut turn.entries {
                if let TranscriptEntry::Tool(call) = entry {
                    change(call);
                }
            }
            turn.live_children.values_mut().for_each(&change);
        }
        view.index_approvals();
    }
    model.prepared = Preparer::default().prepare(&model);
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

fn script(app: &App) -> (Q<SessionId>, ToolCallId) {
    let session = app.active.unwrap();
    let view = app.model.transcript(session).unwrap();
    let mut calls = view.turns.iter().flat_map(|turn| turn.tool_calls());
    (session, calls.find(|c| c.tool == "run_script").unwrap().id)
}

/// Every text on screen in a light and a dark window; writes both when asked to.
fn texts(app: &mut App, name: &str, (width, height): (u16, u16)) -> Vec<String> {
    let mut texts = Vec::new();
    app.viewport = iced::Size::new(f32::from(width), f32::from(height));
    for dark in [false, true] {
        app.appearance = Appearance::new(app.appearance.settings(), dark);
        let mut harness = Harness::with_renderer(app.view(), width, height, software_renderer());
        let probe = harness.measure();
        texts = probe.text().map(str::to_owned).collect();
        let pixmap = harness.draw(Pal::new(dark), iced::mouse::Cursor::Unavailable);
        if let Some(directory) = std::env::var_os("HN_CODE_RENDER_PNG_DIR") {
            let theme = if dark { "dark" } else { "light" };
            let name = format!("script-{name}-{theme}");
            write_png(&pixmap, std::path::Path::new(&directory), &name);
        }
    }
    texts
}

fn has(texts: &[String], needle: &str) -> bool {
    texts.iter().any(|text| text.contains(needle))
}

const WINDOW: (u16, u16) = (1100, 1150);

#[test]
fn a_closed_script_still_shows_what_runs_and_what_waits() {
    let mut app = app();
    let seen = texts(&mut app, "running", WINDOW);
    for expected in [
        "Running script",
        "Run every suite and format what changed",
        "12 of 27 calls finished",
        "2 failed",
        "Latest: Running cargo test étape_14",
        "Running cargo test étape_1",
        "5 waiting for approval",
        "Deny all from this script",
        "Line 4: tools.run_command(command=f\"cargo test {suite}\")",
        "cargo test étape_0",
        "1–3 of 5",
    ] {
        assert!(has(&seen, expected), "missing {expected}: {seen:#?}");
    }
    assert!(!has(&seen, "import"), "the source stays closed");
    let cards = seen.iter().filter(|text| *text == "Allow once").count();
    assert_eq!(cards, 3, "cards on screen, none for the script itself");
}

#[test]
fn a_waiting_message_shows_until_the_script_takes_it() {
    let mut app = app();
    let steer = client_present::steer_pending();
    assert!(!has(&texts(&mut app, "steer", WINDOW), steer));
    let session = app.active.unwrap();
    let queue = crate::tests::live::queue::steering(session);
    let model = Arc::make_mut(&mut app.model);
    model.queues.insert(session, Arc::new(queue));
    assert!(has(&texts(&mut app, "steer", WINDOW), steer));
}

#[test]
fn a_narrow_window_fits_the_card() {
    let seen = texts(&mut app(), "narrow", (420, 1400));
    assert!(has(&seen, "Deny all from this script"));
}

#[test]
fn moving_on_shows_the_cards_after_the_first_ones() {
    let mut app = app();
    for _ in 0..4 {
        drop(app.run_command(CommandId::NextApproval));
    }
    let seen = texts(&mut app, "moved", WINDOW);
    assert!(has(&seen, "4–5 of 5"), "{seen:#?}");
}

#[test]
fn unread_arguments_are_marked_and_only_refusing_is_offered() {
    let mut app = app();
    change(&mut app, |call| {
        if call.approval.is_none() {
            return;
        }
        let blob = BlobRefView {
            digest: BlobDigest::of(b"long"),
            size: 40_000,
            media_type: "application/json".into(),
        };
        let preview = r#"{"command":"cat <<EOF\nfirst line\nsecond li"#;
        call.approval.as_mut().unwrap().args_preview = preview.into();
        call.args = ContentView::Blob {
            blob,
            preview: preview.into(),
        };
    });
    let seen = texts(&mut app, "unread", WINDOW);
    assert!(has(&seen, client_present::incomplete_args()), "{seen:#?}");
    assert!(has(&seen, client_present::fetching_args()));
    assert!(has(&seen, "Don't allow"));
}

#[test]
fn a_line_outside_the_source_is_clamped() {
    let mut app = app();
    change(&mut app, |call| {
        if let ToolOrigin::Script { line_hint, .. } = &mut call.origin {
            *line_hint = Some(9_000);
        }
    });
    assert!(has(
        &texts(&mut app, "clamped", WINDOW),
        "Line 7: print(len(results))"
    ));
}

fn row(n: u32, parent: ToolCallId) -> ScriptRowView {
    let (tool, args) = match n % 3 {
        0 => ("read_file", format!(r#"{{"path":"src/étape_{n}.rs"}}"#)),
        1 => ("search", format!(r#"{{"pattern":"étape_{n}"}}"#)),
        _ => (
            "run_command",
            format!(r#"{{"command":"cargo test étape_{n}"}}"#),
        ),
    };
    let failed = n == 5;
    ScriptRowView {
        call_id: ToolCallId::from_bytes([u8::try_from(n + 1).unwrap(); 16]),
        turn_id: TurnId::from_bytes([1; 16]),
        round: 1,
        origin: ToolOrigin::Script {
            parent,
            ordinal: n,
            line_hint: None,
        },
        tool: tool.into(),
        subject: client_state::re_exports::ToolSubject::Other(tool.try_into().unwrap()),
        args_digest: BlobDigest::of(args.as_bytes()),
        args_size: args.len() as u64,
        args_preview: args,
        args: None,
        started: true,
        status: Some(if failed {
            ToolStatus::Error
        } else {
            ToolStatus::Ok
        }),
        exit_code: Some(i32::from(failed)),
        duration_ms: Some(20),
        partial_effects: Effects::None,
        capture: None,
        output: None,
        diff: None,
        summary: None,
        child_digest: None,
        requested_seq: u64::from(n) + 1,
    }
}

#[test]
fn a_failed_script_reads_as_failed_and_opens_onto_its_calls() {
    let mut app = app();
    let (session, id) = script(&app);
    change(&mut app, |call| {
        if call.id == id {
            call.child_summary.completed = 27;
            call.child_summary.statuses[0] = 25;
            call.state = ToolCallState::Completed(Box::new(ToolResultView {
                status: ToolStatus::Error,
                exit_code: None,
                summary: "ValueError: no suites".into(),
                output: None,
                output_preview:
                    "Traceback (most recent call last):\n  line 3\nValueError: no suites".into(),
                truncated: false,
                diff: None,
                duration_ms: Some(83_000),
                partial_effects: Effects::None,
                at: call.requested_at,
                child_digest: None,
                capture: None,
                store_manifest: None,
            }));
        }
    });
    let closed = texts(&mut app, "failed", WINDOW);
    assert!(has(&closed, "Ran script"));
    assert!(
        has(&closed, "Failed, 27 calls, 2 failed, 1m23s"),
        "{closed:#?}"
    );
    assert!(!has(&closed, "Done"));
    assert!(!has(&closed, "waiting for approval"));

    drop(app.update(Message::ToggleRow(RowKey {
        session,
        row: RowId::Tool(id),
    })));
    let request = app.scripts.history((session, id)).unwrap().request();
    let page = ScriptPageView {
        head_seq: 90,
        head_hash: EventHash::from_bytes([1; 32]),
        total: 27,
        rows: (0..27).map(|n| row(n, id)).collect(),
        next: None,
    };
    Arc::make_mut(&mut app.model).set_read(request, Ok(IntentReply::Children(page)));
    let open = texts(&mut app, "history", (1100, 1500));
    for expected in [
        "ValueError: no suites",
        "suites = await tools.search",
        "src/étape_0.rs",
        "Calls 1–20 of 27",
    ] {
        assert!(has(&open, expected), "missing {expected}: {open:#?}");
    }
    assert!(!has(&open, "étape_20"), "the next page is not drawn");
}

#[test]
fn approvals_ahead_of_replay_show_with_only_a_way_to_refuse() {
    let mut app = app();
    let session = app.active.unwrap();
    let ask = |n: u8| client_state::view::AheadApproval {
        id: client_state::re_exports::ApprovalId::from_bytes([n; 16]),
        turn: TurnId::from_bytes([n; 16]),
        call: ToolCallId::from_bytes([n; 16]),
        tool: "run_command".into(),
        effects: Vec::new(),
        args_preview: format!(r#"{{"command":"make step_{n}"}}"#),
        requested_seq: 900 + u64::from(n),
        requested_at: client_state::re_exports::Timestamp::UNIX_EPOCH,
    };
    let mut script = row(1, ToolCallId::from_bytes([1; 16]));
    script.call_id = ToolCallId::from_bytes([90; 16]);
    script.tool = "run_script".into();
    let child = |n: u8| {
        let mut child = row(1, ToolCallId::from_bytes([90; 16]));
        child.call_id = ToolCallId::from_bytes([n; 16]);
        child.tool = "run_command".into();
        child.args_preview = format!(r#"{{"command":"make open_{n}"}}"#);
        child
    };
    script.args_preview = r##"{"code":"# Deploy every step"}"##.into();
    script.subject = client_state::re_exports::ToolSubject::Delegated {
        short_description: client_state::re_exports::BoundedText::new("Deploy every step").unwrap(),
    };
    let mut model = (*app.model).clone();
    let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
    view.turns.clear();
    view.active_path.clear();
    view.index_approvals();
    view.sync = client_state::view::SyncState::CatchingUp;
    view.ahead = Some(Arc::new(client_state::view::AheadView {
        tag: 905,
        approvals: (1..=5).map(ask).collect(),
        more: false,
        script: Some(Box::new(script)),
        children: (1..=7).map(child).collect(),
        children_omitted: 2,
    }));
    app.model = Arc::new(model);
    let seen = texts(&mut app, "ahead", (1100, 600));
    for expected in [
        "5 waiting for approval",
        "Running script Deploy every step",
        "Run make step_1",
        "+2 more",
        client_present::ahead_limits(),
        "4 open calls",
        "make open_6",
    ] {
        assert!(has(&seen, expected), "missing {expected}: {seen:#?}");
    }
    assert!(!has(&seen, "make step_4"));
    let deny = client_present::approval_answer(client_present::ApprovalAnswer::Deny);
    assert_eq!(seen.iter().filter(|text| *text == deny).count(), 3);
    assert!(!has(&seen, "Allow"), "{seen:#?}");
    // A waiting call is not listed a second time.
    assert!(!has(&seen, "make open_1"), "{seen:#?}");

    let mut model = (*app.model).clone();
    let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
    let ahead = Arc::make_mut(view.ahead.as_mut().unwrap());
    ahead.approvals.clear();
    app.model = Arc::new(model);
    let seen = texts(&mut app, "running-ahead", (1100, 600));
    for expected in [
        "9 open calls",
        "make open_1",
        "Running script Deploy every step",
    ] {
        assert!(has(&seen, expected), "missing {expected}: {seen:#?}");
    }
    for absent in ["waiting for approval", client_present::ahead_limits(), deny] {
        assert!(!has(&seen, absent), "{absent}: {seen:#?}");
    }
}
