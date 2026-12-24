//! Script calls and the approvals under them in the sinks and the prompt.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ApprovalId, BlobDigest, Timestamp, ToolCallId, ToolOrigin};
use client_state::view::{
    AheadApproval, AheadView, BlobChunkView, BlobRefView, ContentView, DiffFileView,
    DiffSummaryView, FileChange, IntentFailure, IntentId, IntentReply, IntentStatus, ReadRequest,
    SessionView, ToolArgsOf, ToolArgsView, ToolCallState, ToolCallView, ToolStatus,
};

use tui_inline::{ApprovalPrompt, ChangeState, ComposerKey, PromptAction, PromptKey};

use super::transcript::{running, tool_call, view, with_tool};
use crate::plain::{JsonSink, PlainSink};
use crate::tui::args::{ArgsRead, Known};
use crate::tui::attention::{next_approval, pending_approval, script_approvals};
use crate::tui::status::{Clock, session_parts};

const SCRIPT: ToolCallId = ToolCallId::from_bytes([60; 16]);
const SOURCE: &str = r##"{"code": "# Clean up\nfor f in files:\n    await run(f)"}"##;

fn approval(n: u8) -> ApprovalId {
    ApprovalId::from_bytes([n; 16])
}

fn child(n: u8, line: Option<u32>) -> ToolCallView {
    let mut call = tool_call(false);
    call.id = ToolCallId::from_bytes([n; 16]);
    call.origin = ToolOrigin::Script {
        parent: SCRIPT,
        ordinal: u32::from(n),
        line_hint: line,
    };
    let card = call.approval.as_mut().unwrap();
    card.id = approval(n);
    // Requested in the reverse order of their ids.
    card.requested_seq = 100 - u64::from(n);
    call.requested_seq = card.requested_seq;
    call
}

fn script(completed: bool) -> ToolCallView {
    let mut call = tool_call(completed);
    call.id = SCRIPT;
    call.tool = String::from("run_script");
    call.approval = None;
    call.args = ContentView::Inline(String::from(SOURCE));
    call.child_summary.admitted = 3;
    call
}

fn waiting() -> SessionView {
    let mut view = with_tool(view(&[], running()), script(false));
    let turn = Arc::make_mut(&mut view.turns[0]);
    for call in [child(1, None), child(2, Some(3)), child(3, Some(900))] {
        turn.live_children.insert(call.id, call);
    }
    view.index_approvals();
    view
}

#[test]
fn approvals_under_a_running_script_reach_both_sinks_in_request_order() {
    let mut plain = PlainSink::new();
    let prompts: Vec<_> = plain
        .lines(Some(&waiting()))
        .into_iter()
        .filter(|line| line.starts_with("? approval"))
        .collect();
    assert_eq!(prompts.len(), 3, "{prompts:?}");
    for (prompt, (id, origin)) in prompts.iter().zip([
        (3, "(from a script, line 3)"),
        (2, "(from a script, line 3)"),
        (1, "(from a script)"),
    ]) {
        assert!(prompt.contains(&approval(id).to_string()), "{prompt}");
        assert!(prompt.contains(origin), "{prompt}");
    }

    let mut json = JsonSink::new();
    let records: Vec<_> = json
        .records(&waiting())
        .into_iter()
        .filter(|record| record["type"] == "approval_requested")
        .collect();
    assert_eq!(records.len(), 3);
    assert_eq!(records[0]["approval"], approval(3).to_string());
    assert_eq!(records[0]["script"]["tool_call"], SCRIPT.to_string());
    assert_eq!(records[0]["script"]["line"], 3, "clamped to the source");
    assert!(records[2]["script"]["line"].is_null());
    assert_eq!(records[0]["args_complete"], true);
    assert!(json.records(&waiting()).is_empty(), "each prints once");
}

#[test]
fn a_failed_script_prints_as_failed_with_its_counts() {
    let mut call = script(true);
    call.child_summary.completed = 3;
    call.child_summary.statuses[0] = 2;
    call.child_summary.statuses[1] = 1;
    let ToolCallState::Completed(result) = &mut call.state else {
        panic!("completed");
    };
    result.status = ToolStatus::Error;
    let view = with_tool(view(&[], running()), call);
    let lines = PlainSink::new().lines(Some(&view)).join("\n");
    assert!(lines.contains("● Ran script Clean up"), "{lines}");
    assert!(lines.contains("3 calls, 1 failed"), "{lines}");
    assert!(!lines.contains("done"), "{lines}");
    let records = JsonSink::new().records(&view);
    let record = records.last().unwrap();
    assert_eq!(record["status"], "error");
    assert_eq!(record["children"]["statuses"]["ok"], 2);
    assert_eq!(record["children"]["statuses"]["error"], 1);
}

#[test]
fn the_prompt_walks_the_queue_and_denies_only_its_own_script() {
    let mut view = waiting();
    let order = [approval(3), approval(2), approval(1)];
    let mut selected = None;
    for expected in [order[0], order[1], order[2], order[0]] {
        let shown = pending_approval(&view, selected, None).unwrap();
        assert_eq!(shown.request.approval(), expected);
        selected = next_approval(&view, selected);
    }
    assert_eq!(script_approvals(&view, approval(2)), order);
    // An answered selection falls back to the oldest.
    Arc::make_mut(&mut view.turns[0])
        .live_children
        .remove(&ToolCallId::from_bytes([1; 16]));
    view.index_approvals();
    let shown = pending_approval(&view, Some(approval(1)), None).unwrap();
    assert_eq!(shown.request.approval(), order[0]);

    let own = with_tool(waiting(), tool_call(false));
    assert!(
        script_approvals(&own, super::transcript::APPROVAL).is_empty(),
        "a call of the model has no script"
    );
}

fn long_call(text: &str) -> ToolCallView {
    let mut call = child(2, None);
    let blob = BlobRefView {
        digest: BlobDigest::of(text.as_bytes()),
        size: text.len() as u64,
        media_type: String::from("application/json"),
    };
    call.args = ContentView::Blob {
        blob: blob.clone(),
        preview: String::from("{\"comm"),
    };
    let card = call.approval.as_mut().unwrap();
    card.args_digest = blob.digest;
    card.args_size = blob.size;
    card.args = Some(blob);
    call
}

#[test]
fn exact_arguments_are_read_by_request_id_and_a_failed_read_stays_unavailable() {
    let text = r#"{"command": "cargo test"}"#;
    let call = long_call(text);
    let session = waiting().session;
    let range = |offset: usize, data: &str| {
        IntentReply::ToolArgs(ToolArgsView {
            of: ToolArgsOf::Approval(approval(2)),
            digest: BlobDigest::of(text.as_bytes()),
            offset: offset as u64,
            total_size: text.len() as u64,
            data: data.as_bytes().to_vec(),
        })
    };
    let (mut read, next) = ArgsRead::start(session, &call, Some(20)).unwrap();
    assert!(matches!(
        next,
        Some(ReadRequest::ReadToolArgs { offset: 0, len: 20, of: ToolArgsOf::Approval(id), .. })
            if id == approval(2)
    ));
    read.sent(IntentId::new(4));
    assert!(read.waits_for(IntentId::new(4)) && !read.waits_for(IntentId::new(5)));
    assert_eq!(read.known(), Some(Known::Reading));
    let (head, tail) = text.split_at(20);
    let next = read.push(&range(0, head));
    assert!(matches!(
        next,
        Some(ReadRequest::ReadToolArgs { offset: 20, .. })
    ));
    assert!(read.push(&range(20, tail)).is_none());
    assert_eq!(read.known(), Some(Known::Exact(text)));

    let (mut wrong, _) = ArgsRead::start(session, &call, Some(64)).unwrap();
    let forged = text.replace("test", "nope");
    assert!(wrong.push(&range(0, &forged)).is_none());
    assert_eq!(
        wrong.known(),
        Some(Known::Unavailable),
        "the digest is checked"
    );
    let (offline, next) = ArgsRead::start(session, &call, None).unwrap();
    assert!(next.is_none() && offline.failed());
    assert!(ArgsRead::start(session, &child(2, None), Some(64)).is_none());
}

const DIFF: &str = "--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,1 @@\n-old\n+new\n";

/// `call` as a write that proposes `DIFF`.
fn proposing(mut call: ToolCallView) -> ToolCallView {
    call.tool = String::from("write");
    let card = call.approval.as_mut().unwrap();
    card.tool = String::from("write");
    card.proposed_diff = Some(DiffSummaryView {
        blob: BlobRefView {
            digest: BlobDigest::of(DIFF.as_bytes()),
            size: DIFF.len() as u64,
            media_type: String::from("text/plain"),
        },
        files: vec![DiffFileView {
            path: String::from("a.txt"),
            change: FileChange::Modified,
            insertions: 1,
            deletions: 1,
        }],
        files_total: 1,
        insertions: 1,
        deletions: 1,
    });
    call
}

fn chunk(offset: usize, data: &str) -> IntentReply {
    IntentReply::BlobChunk(BlobChunkView {
        digest: BlobDigest::of(DIFF.as_bytes()),
        offset: offset as u64,
        total_size: DIFF.len() as u64,
        data: data.as_bytes().to_vec(),
        last: offset + data.len() == DIFF.len(),
    })
}

#[test]
fn the_sinks_say_what_a_waiting_write_changes() {
    let call = proposing(tool_call(false));
    let view = with_tool(view(&[], running()), call);
    let lines = PlainSink::new().lines(Some(&view));
    let note = "(adds 1 line, removes 1; `hn-code approvals --session ";
    assert!(lines.iter().any(|line| line.contains(note)), "{lines:?}");
    let records = JsonSink::new().records(&view);
    let diff = &records
        .iter()
        .find(|record| record["type"] == "approval_requested")
        .unwrap()["proposed_diff"];
    assert_eq!(diff["files"][0]["path"], "a.txt");
    assert_eq!(
        (&diff["insertions"], &diff["deletions"]),
        (&1.into(), &1.into())
    );
}

#[test]
fn a_proposed_diff_is_read_before_the_arguments_and_instead_of_them() {
    let session = waiting().session;
    for call in [child(2, None), long_call(r#"{"path":"a.txt"}"#)] {
        let (mut read, next) = ArgsRead::start(session, &proposing(call), Some(30)).unwrap();
        assert!(matches!(
            next,
            Some(ReadRequest::ReadBlob { offset: 0, .. })
        ));
        assert_eq!(read.change(), Some(&ChangeState::Reading));
        let (head, tail) = DIFF.split_at(30);
        let next = read.push(&chunk(0, head));
        assert!(matches!(
            next,
            Some(ReadRequest::ReadBlob { offset: 30, .. })
        ));
        assert!(read.push(&chunk(30, tail)).is_none());
        let Some(ChangeState::Ready(change)) = read.change() else {
            panic!("the diff is ready");
        };
        assert_eq!(change.lines().len(), 2);
        assert_eq!((read.known(), read.failed()), (None, false));
    }
}

#[test]
fn an_unreadable_diff_makes_way_for_the_arguments() {
    let session = waiting().session;
    let text = r#"{"path":"a.txt"}"#;
    let long = proposing(long_call(text));
    let (mut read, _) = ArgsRead::start(session, &long, Some(4_096)).unwrap();
    read.sent(IntentId::new(4));
    let next = read.push(&chunk(0, &DIFF.replace("new", "bad")));
    assert!(matches!(next, Some(ReadRequest::ReadToolArgs { .. })));
    assert!(!read.waits_for(IntentId::new(4)), "a new read follows");
    assert_eq!(read.change(), Some(&ChangeState::Unreadable));
    assert_eq!(read.known(), Some(Known::Reading));
    assert!(read.fail().is_none());
    assert_eq!(read.known(), Some(Known::Unavailable));

    let inline = proposing(child(2, None));
    let (mut read, _) = ArgsRead::start(session, &inline, Some(4_096)).unwrap();
    assert!(read.fail().is_none(), "the arguments are at hand");
    assert!(read.failed(), "so that a reconnect tries the diff again");
    let (offline, next) = ArgsRead::start(session, &inline, None).unwrap();
    assert!(next.is_none() && offline.failed());
}

#[test]
fn a_change_whose_read_is_lost_can_be_approved_again() {
    let session = waiting().session;
    let shown = |call: &ToolCallView, read: &ArgsRead| {
        let view = with_tool(view(&[], running()), call.clone());
        let request = pending_approval(&view, None, Some(read)).unwrap().request;
        let mut prompt = ApprovalPrompt::new(request);
        let action = prompt.apply(PromptKey::Key(ComposerKey::Char('a')));
        action == PromptAction::Approve { remember: false }
    };
    let failed = |failure| Some(IntentStatus::Failed(failure));
    for lost in [
        failed(IntentFailure::ConnectionLost),
        failed(IntentFailure::Timeout),
        failed(IntentFailure::NotConnected),
        Some(IntentStatus::Completed(IntentReply::Done)),
        // The event with the answer was missed.
        None,
    ] {
        for call in [tool_call(false), long_call(r#"{"path":"a.txt"}"#)] {
            let call = proposing(call);
            let (mut read, _) = ArgsRead::start(session, &call, Some(30)).unwrap();
            assert!(read.settle(&IntentStatus::Queued).is_none());
            assert!(!shown(&call, &read), "nobody has seen the change");
            let _args = match &lost {
                Some(status) => read.settle(status),
                None => read.missed(),
            };
            assert_eq!(read.change(), Some(&ChangeState::Unreadable), "{lost:?}");
            assert!(shown(&call, &read), "{lost:?}");
        }
    }
}

#[test]
fn missed_events_leave_a_finished_read_alone() {
    let session = waiting().session;
    let call = proposing(child(2, None));
    let (mut read, _) = ArgsRead::start(session, &call, Some(4_096)).unwrap();
    assert!(read.push(&chunk(0, DIFF)).is_none());
    assert!(read.missed().is_none());
    assert!(matches!(read.change(), Some(ChangeState::Ready(_))));
}

#[test]
fn the_status_line_tells_what_waits_and_runs_beyond_the_replayed_part() {
    let mut session = view(&[], running());
    let facts = |session: &SessionView| -> Vec<String> {
        session_parts(session, false, Clock::UTC, None)
            .into_iter()
            .filter(|part| part.contains("catching up"))
            .collect()
    };
    assert!(facts(&session).is_empty());
    let ask = AheadApproval {
        id: approval(1),
        turn: session.turns[0].id,
        call: ToolCallId::from_bytes([1; 16]),
        tool: String::from("run_command"),
        effects: Vec::new(),
        args_preview: String::from("{}"),
        requested_seq: 90,
        requested_at: Timestamp::UNIX_EPOCH,
    };
    let mut ahead = AheadView {
        tag: 100,
        approvals: vec![ask],
        children_omitted: 4,
        ..AheadView::default()
    };
    session.ahead = Some(Arc::new(ahead.clone()));
    // One of the unlisted calls is the one that waits.
    assert_eq!(
        facts(&session),
        [
            "1 waiting for approval (catching up)",
            "3 open calls (catching up)"
        ]
    );
    ahead.approvals.clear();
    ahead.children_omitted = 1;
    session.ahead = Some(Arc::new(ahead));
    assert_eq!(facts(&session), ["1 open call (catching up)"]);
}
