//! The stored diff of a waiting write: reading it, failing to, and answering meanwhile.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::BlobDigest;
use client_state::view::{
    ApprovalDecision, BlobChunkView, BlobRefView, ClientEvent, ContentView, DiffSummaryView,
    FileChange, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, ReadRequest,
    ToolArgsOf, ToolArgsView, ToolCallView, TranscriptEntry,
};

use client_runtime::RuntimeEvent;

use crate::app::{App, CommandId, Message};
use crate::approvals::{ApprovalMsg, Exact, ExactArgs, Key, allow_id};

use crate::live::feed::tests::relayed;

use super::super::{Recorder, connected, pending_approval};
use super::{respond, send};

const DIFF: &str = "--- a/a.txt\n+++ b/a.txt\n@@ -7,2 +7,2 @@\n same\n-old\n+new\n";
const ARGS: &str = r#"{"path":"a.txt","content":"same\nnew\n"}"#;

fn summary() -> DiffSummaryView {
    crate::demo::stored("a.txt", FileChange::Modified, DIFF, (1, 1))
}

/// A shell whose waiting write proposes `diff` and holds its arguments inline or as a blob.
fn proposing(long: bool) -> (App, Arc<Recorder>, Key) {
    let (mut app, recorder) = connected();
    let key = pending_approval(&app);
    app.approvals = crate::approvals::ApprovalsUi::default();
    let mut model = (*app.model).clone();
    for master in &mut model.masters {
        master.max_blob_chunk = Some(24);
    }
    let blob = BlobRefView {
        digest: BlobDigest::of(ARGS.as_bytes()),
        size: ARGS.len() as u64,
        media_type: "application/json".into(),
    };
    let view = Arc::make_mut(model.transcripts.get_mut(&key.0).unwrap());
    for turn in &mut view.turns {
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Tool(call) = entry
                && let Some(approval) = call.approval.as_mut().filter(|a| a.id == key.1)
            {
                approval.proposed_diff = Some(summary());
                approval.args_digest = blob.digest;
                approval.args_size = blob.size;
                call.args = if long {
                    approval.args = Some(blob.clone());
                    ContentView::Blob {
                        blob: blob.clone(),
                        preview: r#"{"path":"a"#.into(),
                    }
                } else {
                    ContentView::Inline(ARGS.into())
                };
            }
        }
    }
    view.index_approvals();
    drop(app.update(Message::Snapshot(Arc::new(model))));
    (app, recorder, key)
}

fn diff_reads(recorder: &Recorder) -> Vec<(IntentId, usize, usize)> {
    let sent = recorder.take_ids().into_iter();
    sent.filter_map(|(id, intent)| match intent {
        Intent::Read(ReadRequest::ReadBlob { offset, len, .. }) => {
            Some((id, usize::try_from(offset).unwrap(), len as usize))
        }
        _ => None,
    })
    .collect()
}

fn args_reads(recorder: &Recorder) -> Vec<IntentId> {
    let sent = recorder.take_ids().into_iter();
    sent.filter_map(|(id, intent)| {
        matches!(intent, Intent::Read(ReadRequest::ReadToolArgs { .. })).then_some(id)
    })
    .collect()
}

fn answer(app: &mut App, id: IntentId, status: IntentStatus) {
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
}

/// Answers every read of the diff with its real bytes.
fn read_all(app: &mut App, recorder: &Recorder) -> usize {
    let mut next = diff_reads(recorder);
    let mut ranges = 0;
    while let Some((id, start, len)) = next.pop() {
        ranges += 1;
        assert!(ranges < 10, "the read ends");
        let end = DIFF.len().min(start + len);
        let chunk = BlobChunkView {
            digest: BlobDigest::of(DIFF.as_bytes()),
            offset: start as u64,
            total_size: DIFF.len() as u64,
            data: DIFF.as_bytes()[start..end].to_vec(),
            last: end == DIFF.len(),
        };
        let reply = IntentReply::BlobChunk(chunk);
        answer(app, id, IntentStatus::Completed(reply));
        next = diff_reads(recorder);
    }
    ranges
}

#[test]
fn a_write_can_be_allowed_once_its_diff_is_on_screen() {
    for long in [false, true] {
        let (mut app, recorder, key) = proposing(long);
        send(&mut app, ApprovalMsg::Approve(key));
        drop(app.view());
        assert!(read_all(&mut app, &recorder) > 1);
        assert!(matches!(
            app.approvals.exact(key),
            Some(Exact::Parsing { diff: true })
        ));
        send(&mut app, ApprovalMsg::Approve(key));
        assert!(
            recorder.take().is_empty(),
            "an unseen change is not allowed, and its arguments are not read too"
        );
        let parsed = ExactArgs::proposed(&summary(), DIFF).map(Arc::new);
        send(&mut app, ApprovalMsg::ExactParsed(key, parsed));
        drop(app.view());
        send(&mut app, ApprovalMsg::Approve(key));
        assert_eq!(
            respond(&recorder.take()),
            vec![(ApprovalDecision::Approve, None)]
        );
    }
}

#[test]
fn refusing_does_not_wait_for_the_diff() {
    let (mut app, recorder, key) = proposing(false);
    recorder.take();
    send(&mut app, ApprovalMsg::DenyOpen(key));
    drop(app.view());
    send(&mut app, ApprovalMsg::Deny(key));
    assert_eq!(respond(&recorder.take()).len(), 1);
}

#[test]
fn the_shortcut_reaches_a_card_whose_diff_is_read() {
    let (mut app, recorder, key) = proposing(false);
    drop(app.run_command(CommandId::NextApproval));
    assert_eq!(app.approvals.focused(), Some(key));
    assert!(respond(&recorder.take()).is_empty());
}

#[test]
fn a_failed_diff_falls_back_to_the_new_text_and_can_be_read_again() {
    let (mut app, recorder, key) = proposing(false);
    let (id, ..) = diff_reads(&recorder)[0];
    let failed = || IntentStatus::Failed(IntentFailure::NotConnected);
    answer(&mut app, id, failed());
    assert!(matches!(app.approvals.exact(key), Some(Exact::Failed)));
    drop(app.view());
    send(&mut app, ApprovalMsg::ReadExact(key));
    let (id, ..) = diff_reads(&recorder)[0];
    answer(&mut app, id, failed());
    // The whole new text came inline and is on the card.
    send(&mut app, ApprovalMsg::Approve(key));
    assert_eq!(respond(&recorder.take()).len(), 1);
}

#[test]
fn a_diff_that_does_not_add_up_falls_back_to_reading_the_arguments() {
    let (mut app, recorder, key) = proposing(true);
    read_all(&mut app, &recorder);
    let wrong = crate::demo::stored("a.txt", FileChange::Modified, DIFF, (5, 1));
    assert!(ExactArgs::proposed(&wrong, DIFF).is_none());
    send(&mut app, ApprovalMsg::ExactParsed(key, None));
    let id = args_reads(&recorder)[0];
    send(&mut app, ApprovalMsg::Approve(key));
    drop(app.view());
    assert!(respond(&recorder.take()).is_empty(), "nothing is shown yet");
    let range = ToolArgsView {
        of: ToolArgsOf::Approval(key.1),
        digest: BlobDigest::of(ARGS.as_bytes()),
        offset: 0,
        total_size: ARGS.len() as u64,
        data: ARGS.as_bytes()[..24].to_vec(),
    };
    let reply = IntentReply::ToolArgs(range);
    answer(&mut app, id, IntentStatus::Completed(reply));
    let id = args_reads(&recorder)[0];
    answer(
        &mut app,
        id,
        IntentStatus::Failed(IntentFailure::NotConnected),
    );
    send(&mut app, ApprovalMsg::Approve(key));
    drop(app.view());
    assert!(
        respond(&recorder.take()).is_empty(),
        "neither could be read"
    );
}

/// Applies what the feed makes of a gap and a late `reply` to `id`.
async fn miss_then_answer(app: &mut App, id: IntentId, reply: IntentReply) {
    let late = ClientEvent::Intent {
        id,
        status: IntentStatus::Completed(reply),
        action: None,
    };
    let events = [
        RuntimeEvent::Resync { missed: 1 },
        RuntimeEvent::Client(late),
    ];
    for message in relayed(events).await {
        // The scripted runtime knows no sessions; the app keeps its own.
        if !matches!(message, Message::Snapshot(_)) {
            drop(app.update(message));
        }
    }
}

/// The complete diff as one reply.
fn whole_diff() -> IntentReply {
    IntentReply::BlobChunk(BlobChunkView {
        digest: BlobDigest::of(DIFF.as_bytes()),
        offset: 0,
        total_size: DIFF.len() as u64,
        data: DIFF.as_bytes().to_vec(),
        last: true,
    })
}

#[tokio::test]
async fn a_missed_diff_leaves_the_new_text_and_another_try() {
    let (mut app, recorder, key) = proposing(false);
    let (id, ..) = diff_reads(&recorder)[0];
    miss_then_answer(&mut app, id, whole_diff()).await;
    assert!(
        matches!(app.approvals.exact(key), Some(Exact::Failed)),
        "the late reply changes nothing"
    );
    drop(app.view());
    send(&mut app, ApprovalMsg::ReadExact(key));
    let (again, ..) = diff_reads(&recorder)[0];
    assert_ne!(again, id);
    miss_then_answer(&mut app, id, whole_diff()).await;
    send(&mut app, ApprovalMsg::Approve(key));
    assert_eq!(respond(&recorder.take()).len(), 1);
}

#[tokio::test]
async fn missed_long_arguments_end_the_wait_as_well() {
    let (mut app, recorder, key) = proposing(true);
    let (id, ..) = diff_reads(&recorder)[0];
    miss_then_answer(&mut app, id, whole_diff()).await;
    // The arguments are read in place of the diff; that read can be missed too.
    let id = args_reads(&recorder)[0];
    miss_then_answer(&mut app, id, IntentReply::Done).await;
    assert!(matches!(app.approvals.exact(key), Some(Exact::Failed)));
    drop(app.view());
    send(&mut app, ApprovalMsg::ReadExact(key));
    assert_eq!(diff_reads(&recorder).len(), 1, "it can be tried again");
}
