//! Many children: no deadlock, no lost closure, blobs kept while calls are open.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::Effect;
use serde_json::json;
use session::{SessionEvent, re_exports::ToolStatus};
use tokio::time::timeout;
use work_queue::{ItemState, StopScope};

use super::super::{
    approval::approve,
    fixtures::{
        Act, Harness, WAIT, config, device, enqueue, events, script_round, text_round, wait_events,
    },
    stop::stop,
    workspace::{execute, submit},
};
use super::{calls, children, parents, tool};
use crate::{ApprovalNotice, CollectBlobsRequest, SessionHandle};

/// Approves pending calls until none was pending for the whole turn's end.
async fn approve_all(handle: &SessionHandle, done: impl Future<Output = ()>) {
    let mut done = std::pin::pin!(done);
    let index = handle.index_updates();
    loop {
        if let Some(ApprovalNotice::Requested { approval_id, .. }) = index.current().oldest_pending
        {
            handle
                .respond_approval(approve(approval_id, device()))
                .await
                .expect("approved");
        }
        tokio::select! {
            () = &mut done => return,
            () = tokio::time::sleep(Duration::from_millis(1)) => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn gathered_reads_approved_writes_and_commands_finish_without_deadlock() {
    const CHILDREN: usize = 60;
    let mut seed = 7_u32;
    let code: Vec<_> = (0..CHILDREN)
        .map(|_| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let name = ["read", "slow", "write"][(seed >> 16) as usize % 3];
            json!([name, "{}"])
        })
        .collect();
    let scripts = vec![
        script_round("one", json!(code)),
        script_round("two", json!({"calls": code, "batch": 7})),
        text_round("done"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![
        tool("read", Effect::ReadWorkspace, Act::Reply),
        tool(
            "slow",
            Effect::ReadWorkspace,
            Act::Take(Duration::from_millis(2)),
        ),
        tool(
            "write",
            Effect::WriteWorkspace,
            Act::Take(Duration::from_millis(1)),
        ),
    ]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "many").await;
    let commands = [
        submit(&handle, execute()).await,
        submit(&handle, execute()).await,
    ];
    let done = async {
        for item in [item, commands[0], commands[1]] {
            harness
                .wait_item(item, |state| state == &ItemState::Succeeded)
                .await;
        }
    };
    timeout(WAIT * 3, approve_all(&handle, done))
        .await
        .expect("no deadlock");
    let events = events(&handle).await;
    let ended = children(&events);
    assert_eq!(ended.len(), CHILDREN * 2);
    assert!(ended.iter().all(|end| end.status == ToolStatus::Ok));
    assert!(harness.resources.all_released() && !harness.operations.is_active());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_thousand_reads_in_gathers_of_fifty_close_with_an_exact_digest() {
    const CHILDREN: usize = 2_000;
    let code = json!({"calls": calls("read", 50), "repeat": CHILDREN / 50});
    let scripts = vec![script_round("many", code), text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![tool("read", Effect::ReadWorkspace, Act::Reply)]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "many").await;
    timeout(WAIT * 6, async {
        while !harness.item(item).await.state().is_terminal() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("finished in time");
    let events = events(&handle).await;
    let parent = parents(&events)[0];
    let digest = parent.child_digest.as_ref().expect("digest");
    assert_eq!(
        (digest.total as usize, digest.ok as usize),
        (CHILDREN, CHILDREN)
    );
    assert!(digest.peak_open <= 50, "{}", digest.peak_open);
}

#[tokio::test(flavor = "multi_thread")]
async fn collection_during_a_pending_approval_removes_nothing() {
    let scripts = vec![script_round("write", json!(calls("write", 1)))];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![tool("write", Effect::WriteWorkspace, Act::Reply)]);
    let (handle, _exit) = harness.start().await;
    enqueue(&handle, "write").await;
    wait_events(&handle, |events| {
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::ApprovalRequested(_)))
    })
    .await;
    harness
        .blob_port()
        .put_text("staged by the turn".to_owned())
        .await
        .expect("put");
    tokio::time::sleep(Duration::from_millis(20)).await;
    let request = || CollectBlobsRequest {
        after: None,
        max_lookups: 16,
        grace: Duration::from_millis(5),
    };
    let during = handle.collect_blobs(request()).await.expect("collect");
    assert_eq!(during.removed, 0);
    stop(&handle, StopScope::RunningTurn).await;
    let after = async {
        while handle
            .collect_blobs(request())
            .await
            .expect("collect")
            .removed
            == 0
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(WAIT, after).await.expect("collected once idle");
}
