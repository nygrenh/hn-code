//! What an approval request stores: its whole arguments and the change it proposes.
use crate::prelude::*;

use std::sync::Arc;

use agent::{Effect, EffectSet, FileChange, FileDiff, Hunk, Line, LineOp, StructuredDiff};
use session::{ApprovalRequested, SessionEvent, re_exports::BlobRef};

use super::{
    approval::pending_approval,
    fixtures::{Act, FakeTool, Harness, config, enqueue, events, text_round, tool_round},
};
use crate::{SessionBlobs, SessionHandle};

/// The approval of one `write` call with `args`, whose tool proposes `diff`.
async fn requested(
    args: &str,
    diff: Option<StructuredDiff>,
) -> (Harness, SessionHandle, ApprovalRequested) {
    let scripts = vec![tool_round("c1", "write", args), text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let tool = FakeTool::new("write", EffectSet::from(Effect::WriteWorkspace), Act::Reply);
    let tool = match diff {
        Some(diff) => tool.proposing(diff),
        None => tool,
    };
    harness.with_tools(vec![Arc::new(tool)]);
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "edit").await;
    pending_approval(&handle).await;
    let request = events(&handle)
        .await
        .into_iter()
        .find_map(|event| match event {
            SessionEvent::ApprovalRequested(request) => Some(*request),
            _ => None,
        });
    (harness, handle, request.expect("requested"))
}

async fn text_of(harness: &Harness, blob: &BlobRef) -> String {
    let limit = usize::try_from(blob.size).expect("size");
    let bytes = harness.blob_port().read_prefix(blob, limit).await;
    String::from_utf8(bytes.expect("read").expect("stored")).expect("text")
}

/// A new file of `lines` equal lines.
fn new_file(lines: u32, text: &str) -> StructuredDiff {
    let line = Line {
        op: LineOp::Insert,
        text: text.to_owned(),
    };
    StructuredDiff {
        files: vec![FileDiff {
            path: "new.txt".to_owned(),
            old_path: None,
            change: FileChange::Added,
            hunks: vec![Hunk {
                old_start: 0,
                old_len: 0,
                new_start: 1,
                new_len: lines,
                lines: vec![line; lines as usize],
            }],
        }],
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn arguments_longer_than_the_preview_are_stored_whole() {
    let args = format!(r#"{{"path":"a","text":"{}"}}"#, "x".repeat(3000));
    let (harness, _handle, request) = requested(&args, None).await;
    let blob = request.args.expect("the whole arguments");
    assert_eq!(
        (blob.digest, blob.size),
        (request.args_digest, request.args_size)
    );
    assert_eq!(text_of(&harness, &blob).await, args);
    assert!(args.starts_with(request.args_preview.as_str()));
    assert_eq!(request.proposed_diff, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proposed_diff_is_stored_with_its_text_and_counts() {
    let (harness, _handle, request) = requested("{}", Some(new_file(2, "hello"))).await;
    assert_eq!(request.args, None, "short arguments stay in the event");
    let diff = request.proposed_diff.expect("a diff");
    assert_eq!(
        (diff.files_total, diff.insertions, diff.deletions),
        (1, 2, 0)
    );
    assert_eq!(diff.files.as_slice()[0].path.as_str(), "new.txt");
    let text = text_of(&harness, &diff.blob).await;
    assert!(text.contains("+++ b/new.txt"), "{text}");
    assert_eq!(text.matches("+hello").count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_diff_too_long_for_an_approval_is_left_out() {
    let long = new_file(1025, &"x".repeat(1024));
    let (_harness, _handle, request) = requested("{}", Some(long)).await;
    assert_eq!(request.proposed_diff, None);
}
