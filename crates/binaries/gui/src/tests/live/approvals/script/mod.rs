//! Approvals under a script: order, moving on, refusing all, and exact arguments.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{BlobDigest, EventHash, SessionId, ToolCallId};
use client_state::view::{
    AheadApproval, AheadView, ApprovalDecision, BlobChunkView, BlobRefView, ChildCursor,
    ClientEvent, ContentView, Fetch, Intent, IntentFailure, IntentId, IntentReply, IntentStatus,
    Mutation, MutationKind, PendingState, PendingView, Q, ReadRequest, ScriptPageView, ToolArgsOf,
    ToolArgsView, ToolCallView, TranscriptEntry,
};

use crate::app::{App, CommandId, Message};
use crate::approvals::{ApprovalMsg, Exact, ExactArgs, Key};
use crate::conversation::keys::{RowId, RowKey};
use crate::conversation::script::{ScriptMsg, ScriptSource, Source};
use crate::demo::{Spec, stress};
use crate::live::IntentSink;
use crate::persist::UiState;

use super::super::{Recorder, live_app};
use super::{respond, send};

const SPEC: Spec = Spec {
    turns: 2,
    code_lines: 1,
    table_rows: 1,
    output_lines: 1,
    children: 15,
};

/// A connected shell on a session whose script has five waiting calls.
fn gathering(fail: bool) -> (App, Arc<Recorder>, Q<SessionId>, ToolCallId) {
    let model = stress(SPEC).unwrap();
    let (mut app, recorder) = live_app(fail);
    app.setup.finished = true;
    drop(app.update(Message::Snapshot(Arc::new(model))));
    crate::demo::show_sample(&mut app);
    recorder.take();
    let session = app.active.unwrap();
    let script = app
        .model
        .transcript(session)
        .unwrap()
        .turns
        .iter()
        .flat_map(|turn| turn.tool_calls())
        .find(|call| call.tool == "run_script")
        .unwrap()
        .id;
    (app, recorder, session, script)
}

/// The waiting calls of the script, oldest first.
fn waiting(app: &App) -> Vec<Key> {
    let session = app.active.unwrap();
    app.model
        .transcript(session)
        .unwrap()
        .pending_approvals()
        .filter(|(_, call, _)| call.origin.parent().is_some())
        .map(|(_, _, approval)| (session, approval.id))
        .collect()
}

fn change(app: &mut App, change: impl Fn(&mut ToolCallView)) {
    let session = app.active.unwrap();
    let mut model = (*app.model).clone();
    let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
    for turn in &mut view.turns {
        for call in Arc::make_mut(turn).live_children.values_mut() {
            change(call);
        }
    }
    view.index_approvals();
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

fn denials(intents: &[Intent]) -> Vec<Key> {
    intents
        .iter()
        .filter_map(|intent| match intent {
            Intent::Mutate(Mutation::RespondApproval {
                session,
                approval,
                decision: ApprovalDecision::Deny { .. },
                remember: None,
            }) => Some((*session, *approval)),
            _ => None,
        })
        .collect()
}

#[test]
fn deny_all_refuses_each_waiting_call_of_the_script_on_its_own() {
    let (mut app, recorder, session, script) = gathering(false);
    let keys = waiting(&app);
    assert_eq!(keys.len(), 5);
    let answered = keys[1];
    let pending = PendingView {
        intent: IntentId::new(1),
        kind: MutationKind::RespondApproval,
        state: PendingState::InFlight,
    };
    Arc::make_mut(&mut app.model)
        .test_pending
        .insert(crate::approvals::target(answered), pending);
    send(&mut app, ApprovalMsg::DenyScript((session, script)));
    let expected: Vec<Key> = keys.into_iter().filter(|key| *key != answered).collect();
    assert_eq!(denials(&recorder.take()), expected);
}

#[test]
fn the_approval_of_the_model_itself_is_not_refused_with_the_script() {
    let (mut app, recorder, session, script) = gathering(false);
    let own = super::super::pending_approval(&app);
    assert!(!waiting(&app).contains(&own));
    send(&mut app, ApprovalMsg::DenyScript((session, script)));
    assert!(!denials(&recorder.take()).contains(&own));
}

#[test]
fn deny_all_stops_when_an_answer_cannot_be_sent() {
    let (mut app, _recorder, session, script) = gathering(true);
    app.feedback.clear();
    send(&mut app, ApprovalMsg::DenyScript((session, script)));
    assert_eq!(app.feedback.cards().len(), 1);
    assert_eq!(
        app.feedback.cards()[0].count.get(),
        1,
        "one failure, not five"
    );
}

#[test]
fn the_shortcut_walks_the_waiting_calls_and_starts_over() {
    let (mut app, recorder, ..) = gathering(false);
    let own = super::super::pending_approval(&app);
    let mut order = vec![own];
    order.extend(waiting(&app));
    order.push(own);
    for key in order {
        drop(app.run_command(CommandId::NextApproval));
        assert_eq!(app.approvals.focused(), Some(key));
    }
    assert!(
        respond(&recorder.take()).is_empty(),
        "moving answers nothing"
    );
}

#[test]
fn an_answered_card_is_skipped_and_nothing_is_approved_with_it() {
    let (mut app, recorder, ..) = gathering(false);
    let keys = waiting(&app);
    drop(app.run_command(CommandId::NextApproval));
    drop(app.run_command(CommandId::NextApproval));
    send(&mut app, ApprovalMsg::Approve(keys[0]));
    assert_eq!(respond(&recorder.take()).len(), 1);
    // Resolved calls leave the transcript.
    let gone = keys[0].1;
    change(&mut app, |call| {
        if call.approval.as_ref().is_some_and(|a| a.id == gone) {
            call.approval = None;
        }
    });
    drop(app.run_command(CommandId::NextApproval));
    assert_eq!(app.approvals.focused(), Some(keys[1]));
    send(&mut app, ApprovalMsg::Approve(keys[0]));
    assert!(
        respond(&recorder.take()).is_empty(),
        "a stale card answers nothing"
    );
}

const LONG: &str = r#"{"command":"cat <<E\nfirst\nsecond\nE"}"#;

/// Makes the first waiting call's arguments too long to come inline.
fn long_args(app: &mut App) -> Key {
    let key = waiting(app)[0];
    let blob = BlobRefView {
        digest: BlobDigest::of(LONG.as_bytes()),
        size: LONG.len() as u64,
        media_type: "application/json".into(),
    };
    let model = Arc::make_mut(&mut app.model);
    for master in &mut model.masters {
        master.max_blob_chunk = Some(16);
    }
    change(app, |call| {
        if let Some(approval) = &mut call.approval
            && approval.id == key.1
        {
            approval.args_preview = r#"{"command":"#.into();
            approval.args_digest = blob.digest;
            approval.args_size = blob.size;
            approval.args = Some(blob.clone());
            call.args = ContentView::Blob {
                blob: blob.clone(),
                preview: r#"{"command":"#.into(),
            };
        }
    });
    key
}

fn reads(recorder: &Recorder) -> Vec<(IntentId, u64, u32)> {
    let sent = recorder.take_ids().into_iter();
    sent.filter_map(|(id, intent)| match intent {
        Intent::Read(ReadRequest::ReadToolArgs { offset, len, .. }) => Some((id, offset, len)),
        _ => None,
    })
    .collect()
}

fn answer(app: &mut App, id: IntentId, status: IntentStatus) {
    let event = ClientEvent::Intent {
        id,
        status,
        action: None,
    };
    drop(app.update(Message::Client(event)));
}

#[test]
fn long_arguments_are_read_in_ranges_before_they_can_be_allowed() {
    let (mut app, recorder, ..) = gathering(false);
    let key = long_args(&mut app);
    send(&mut app, ApprovalMsg::Approve(key));
    drop(app.view());
    let mut next = reads(&recorder);
    let mut ranges = 0;
    while let Some((id, offset, len)) = next.pop() {
        ranges += 1;
        assert!(ranges < 10, "the read ends");
        let start = usize::try_from(offset).unwrap();
        let end = LONG.len().min(start + len as usize);
        let range = ToolArgsView {
            of: ToolArgsOf::Approval(key.1),
            digest: BlobDigest::of(LONG.as_bytes()),
            offset,
            total_size: LONG.len() as u64,
            data: LONG.as_bytes()[start..end].to_vec(),
        };
        answer(
            &mut app,
            id,
            IntentStatus::Completed(IntentReply::ToolArgs(range)),
        );
        next = reads(&recorder);
    }
    assert!(ranges > 1);
    assert!(matches!(
        app.approvals.exact(key),
        Some(Exact::Parsing { diff: false })
    ));
    let parsed = Arc::new(ExactArgs::new("run_command", LONG));
    send(&mut app, ApprovalMsg::ExactParsed(key, Some(parsed)));
    drop(app.view());
    assert!(recorder.take().is_empty(), "nothing was allowed so far");
    send(&mut app, ApprovalMsg::Approve(key));
    assert_eq!(
        respond(&recorder.take()),
        vec![(ApprovalDecision::Approve, None)]
    );
}

#[test]
fn a_failed_read_leaves_refusing_and_reading_again() {
    let (mut app, recorder, ..) = gathering(false);
    let key = long_args(&mut app);
    let (id, ..) = reads(&recorder)[0];
    answer(
        &mut app,
        id,
        IntentStatus::Failed(IntentFailure::NotConnected),
    );
    assert!(matches!(app.approvals.exact(key), Some(Exact::Failed)));
    drop(app.view());
    send(&mut app, ApprovalMsg::Approve(key));
    assert!(
        recorder.take().is_empty(),
        "unseen arguments are not allowed"
    );
    send(&mut app, ApprovalMsg::ReadExact(key));
    assert_eq!(reads(&recorder).len(), 1);
    send(&mut app, ApprovalMsg::Deny(key));
    assert_eq!(denials(&recorder.take()), vec![key]);
}

/// The history request of the open row, as last sent.
fn history_read(recorder: &Recorder) -> Option<ReadRequest> {
    recorder.take().into_iter().find_map(|intent| match intent {
        Intent::Read(read @ ReadRequest::ReadChildren { .. }) => Some(read),
        _ => None,
    })
}

#[test]
fn an_open_script_reads_its_calls_page_by_page() {
    let (mut app, recorder, session, script) = gathering(false);
    assert!(
        history_read(&recorder).is_none(),
        "a closed row reads nothing"
    );
    let row = RowKey {
        session,
        row: RowId::Tool(script),
    };
    drop(app.update(Message::ToggleRow(row)));
    let first = history_read(&recorder).unwrap();
    assert!(matches!(
        &first,
        ReadRequest::ReadChildren { cursor: None, .. }
    ));
    let next = ChildCursor {
        high_water: 27,
        next_ordinal: 9,
    };
    let page = ScriptPageView {
        head_seq: 9,
        head_hash: EventHash::from_bytes([1; 32]),
        total: 27,
        rows: Vec::new(),
        next: Some(next),
    };
    Arc::make_mut(&mut app.model).set_read(first.clone(), Ok(IntentReply::Children(page)));
    drop(app.view());
    drop(app.update(Message::Script(ScriptMsg::Tick)));
    assert!(
        history_read(&recorder).is_none(),
        "an unchanged page is kept"
    );
    drop(app.update(Message::Script(ScriptMsg::Older((session, script)))));
    let second = history_read(&recorder).unwrap();
    assert!(matches!(
        &second,
        ReadRequest::ReadChildren { cursor: Some(cursor), .. } if *cursor == next
    ));
    let failure = Err(IntentFailure::NotConnected);
    Arc::make_mut(&mut app.model).set_read(second.clone(), failure);
    drop(app.view());
    drop(app.update(Message::Script(ScriptMsg::Tick)));
    assert!(
        history_read(&recorder).is_none(),
        "a failed page waits for you"
    );
    drop(app.update(Message::Script(ScriptMsg::Retry((session, script)))));
    assert_eq!(history_read(&recorder), Some(second));
    drop(app.update(Message::Script(ScriptMsg::Newer((session, script)))));
    assert_eq!(history_read(&recorder), Some(first));
    drop(app.update(Message::ToggleRow(row)));
    assert!(app.scripts.history((session, script)).is_none());
}

/// Makes the script itself too long to come inline; returns its arguments.
fn long_script(app: &mut App, script: ToolCallId) -> String {
    let code = "# Rename everything\\nimport json\\nawait tools.read_file()\\nawait tools.write()";
    let args = format!(r#"{{"code":"{code}"}}"#);
    let model = Arc::make_mut(&mut app.model);
    for master in &mut model.masters {
        master.max_blob_chunk = Some(40);
    }
    let session = app.active.unwrap();
    let mut model = (*app.model).clone();
    let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
    for turn in &mut view.turns {
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Tool(call) = entry
                && call.id == script
            {
                call.args = ContentView::Blob {
                    blob: BlobRefView {
                        digest: BlobDigest::of(args.as_bytes()),
                        size: args.len() as u64,
                        media_type: "application/json".into(),
                    },
                    preview: r##"{"code":"# Ren"##.into(),
                };
            }
        }
    }
    model.prepared = crate::live::prepare::Preparer::default().prepare(&model);
    drop(app.update(Message::Snapshot(Arc::new(model))));
    args
}

fn source_reads(recorder: &Recorder) -> Vec<(IntentId, u64, u32)> {
    let sent = recorder.take_ids().into_iter();
    sent.filter_map(|(id, intent)| match intent {
        Intent::Read(ReadRequest::ReadBlob { offset, len, .. }) => Some((id, offset, len)),
        _ => None,
    })
    .collect()
}

#[test]
fn a_long_script_is_read_whole_and_checked_before_it_replaces_the_preview() {
    let (mut app, recorder, session, script) = gathering(false);
    let key = (session, script);
    // Its waiting calls are on screen and hint at lines, so the closed row reads it too.
    let args = long_script(&mut app, script);
    let mut next = source_reads(&recorder);
    let mut ranges = 0;
    while let Some((id, offset, len)) = next.pop() {
        ranges += 1;
        assert!(ranges < 10, "the read ends");
        let start = usize::try_from(offset).unwrap();
        let end = args.len().min(start + len as usize);
        let chunk = BlobChunkView {
            digest: BlobDigest::of(args.as_bytes()),
            offset,
            total_size: args.len() as u64,
            data: args.as_bytes()[start..end].to_vec(),
            last: end == args.len(),
        };
        answer(
            &mut app,
            id,
            IntentStatus::Completed(IntentReply::BlobChunk(chunk)),
        );
        next = source_reads(&recorder);
    }
    assert!(ranges > 1);
    assert!(matches!(app.scripts.source(key), Some(Source::Parsing)));
    let parsed = ScriptSource::new(&args).map(Arc::new);
    drop(app.update(Message::Script(ScriptMsg::SourceReady(key, parsed))));
    let source = app.scripts.source(key).and_then(Source::ready).unwrap();
    assert_eq!(source.title, "Rename everything");
    assert!(source.text.ends_with("await tools.write()"));
    drop(app.view());
    assert!(source_reads(&recorder).is_empty(), "it is read once");
}

#[test]
fn a_wrong_or_failed_source_keeps_the_preview_and_can_be_read_again() {
    let (mut app, recorder, session, script) = gathering(false);
    let key = (session, script);
    let args = long_script(&mut app, script);
    let (id, ..) = source_reads(&recorder)[0];
    let chunk = BlobChunkView {
        digest: BlobDigest::of(b"another blob"),
        offset: 0,
        total_size: args.len() as u64,
        data: vec![b'x'; 40],
        last: false,
    };
    answer(
        &mut app,
        id,
        IntentStatus::Completed(IntentReply::BlobChunk(chunk)),
    );
    assert!(matches!(app.scripts.source(key), Some(Source::Failed)));
    drop(app.view());
    drop(app.update(Message::Script(ScriptMsg::ReadSource(key))));
    assert_eq!(source_reads(&recorder).len(), 1);
}

#[test]
fn a_source_whose_reply_was_missed_can_be_read_again() {
    let (mut app, recorder, session, script) = gathering(false);
    let key = (session, script);
    let args = long_script(&mut app, script);
    let (id, ..) = source_reads(&recorder)[0];
    drop(app.update(Message::EventsMissed));
    let late = BlobChunkView {
        digest: BlobDigest::of(args.as_bytes()),
        offset: 0,
        total_size: args.len() as u64,
        data: args.clone().into_bytes(),
        last: true,
    };
    answer(
        &mut app,
        id,
        IntentStatus::Completed(IntentReply::BlobChunk(late)),
    );
    assert!(matches!(app.scripts.source(key), Some(Source::Failed)));
    drop(app.update(Message::Script(ScriptMsg::ReadSource(key))));
    assert_eq!(source_reads(&recorder).len(), 1);
}

#[test]
fn an_approval_ahead_of_replay_can_only_be_refused() {
    let (mut app, recorder, session, _) = gathering(false);
    let ahead = AheadApproval {
        id: client_state::re_exports::ApprovalId::from_bytes([91; 16]),
        turn: client_state::re_exports::TurnId::from_bytes([92; 16]),
        call: ToolCallId::from_bytes([93; 16]),
        tool: "run_command".into(),
        effects: Vec::new(),
        args_preview: r#"{"command":"make deploy"}"#.into(),
        requested_seq: 900,
        requested_at: client_state::re_exports::Timestamp::UNIX_EPOCH,
    };
    let key = (session, ahead.id);
    let mut model = (*app.model).clone();
    Arc::make_mut(model.transcripts.get_mut(&session).unwrap()).ahead = Some(Arc::new(AheadView {
        tag: 900,
        approvals: vec![ahead],
        ..AheadView::default()
    }));
    drop(app.update(Message::Snapshot(Arc::new(model))));
    recorder.take();
    drop(app.view());
    send(&mut app, ApprovalMsg::Approve(key));
    send(&mut app, ApprovalMsg::Remember(key));
    send(&mut app, ApprovalMsg::ApproveRemembered(key));
    assert!(respond(&recorder.take()).is_empty());
    send(&mut app, ApprovalMsg::Deny(key));
    assert_eq!(denials(&recorder.take()), vec![key]);
}
