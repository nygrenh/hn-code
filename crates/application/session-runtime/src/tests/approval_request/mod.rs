//! What an approval request stores: its whole arguments.
use crate::prelude::*;

use std::sync::Arc;

use agent::{Effect, EffectSet};
use session::{ApprovalRequested, SessionEvent, re_exports::BlobRef};

use super::{
    approval::pending_approval,
    fixtures::{Act, FakeTool, Harness, config, enqueue, events, text_round, tool_round},
};
use crate::{SessionBlobs, SessionHandle};

/// The approval of one `write` call with `args`.
async fn requested(args: &str) -> (Harness, SessionHandle, ApprovalRequested) {
    let scripts = vec![tool_round("c1", "write", args), text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let tool = FakeTool::new("write", EffectSet::from(Effect::WriteWorkspace), Act::Reply);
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

#[tokio::test(flavor = "multi_thread")]
async fn arguments_longer_than_the_preview_are_stored_whole() {
    let args = format!(r#"{{"path":"a","text":"{}"}}"#, "x".repeat(3000));
    let (harness, _handle, request) = requested(&args).await;
    let blob = request.args.expect("the whole arguments");
    assert_eq!(
        (blob.digest, blob.size),
        (request.args_digest, request.args_size)
    );
    assert_eq!(text_of(&harness, &blob).await, args);
    assert!(args.starts_with(request.args_preview.as_str()));
}
