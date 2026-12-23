//! What a script may read of earlier calls.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::Effect;
use serde_json::json;
use session::re_exports::{Content, ToolStatus};
use work_queue::{ItemState, TurnPayload};

use super::super::{
    branches::{try_submit, turn_lane},
    fixtures::{Act, Harness, config, enqueue, events, script_round, text_round},
};
use super::{parents, tool};

#[tokio::test(flavor = "multi_thread")]
async fn a_script_reads_ancestor_output_and_never_a_sibling_branchs() {
    let scripts = vec![
        script_round("put", json!({"put": "same"})),
        script_round("print", json!({"load": "same"})),
        text_round("first"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![tool("read", Effect::ReadWorkspace, Act::Reply)]);
    let (handle, _exit) = harness.start().await;
    let first = enqueue(&handle, "print").await;
    harness
        .wait_item(first, |state| state == &ItemState::Succeeded)
        .await;
    let recorded = events(&handle).await;
    let printed = parents(&recorded)[1].tool_call_id.to_string();
    let turn = parents(&recorded)[1].turn_id;

    harness
        .provider
        .push(script_round("child", json!({"read": printed})));
    harness.provider.push(text_round("second"));
    let second = enqueue(&handle, "read it").await;
    harness
        .wait_item(second, |state| state == &ItemState::Succeeded)
        .await;

    let unknown = "00000000-0000-0000-0000-000000000001";
    harness
        .provider
        .push(script_round("sibling", json!({"refused": printed})));
    harness
        .provider
        .push(script_round("unknown", json!({"refused": unknown})));
    harness.provider.push(text_round("third"));
    let sibling = try_submit(&handle, turn_lane(TurnPayload::Regenerate { turn }))
        .await
        .expect("regenerate");
    harness
        .wait_item(sibling, |state| state == &ItemState::Succeeded)
        .await;

    let events = events(&handle).await;
    let parents = parents(&events);
    assert_eq!(parents.len(), 5);
    assert!(parents.iter().all(|end| end.status == ToolStatus::Ok));
    assert_eq!(
        parents[1].output.as_ref().map(|blob| blob.digest),
        parents[2].output.as_ref().map(|blob| blob.digest),
        "the descendant read the same bytes"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_pages_the_calls_of_ancestor_scripts_and_never_a_sibling_branchs() {
    let calls = json!([
        ["read", "{}"],
        ["read", "{}"],
        ["read", "{}"],
        ["absent", "{}"]
    ]);
    let scripts = vec![script_round("many", calls), text_round("first")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![tool("read", Effect::ReadWorkspace, Act::Reply)]);
    let (handle, _exit) = harness.start().await;
    let first = enqueue(&handle, "many").await;
    harness
        .wait_item(first, |state| state == &ItemState::Succeeded)
        .await;
    let recorded = events(&handle).await;
    let (turn, parent) = (
        parents(&recorded)[0].turn_id,
        parents(&recorded)[0].tool_call_id,
    );

    harness
        .provider
        .push(script_round("list", json!({"list": turn.to_string()})));
    harness.provider.push(text_round("second"));
    let second = enqueue(&handle, "list").await;
    harness
        .wait_item(second, |state| state == &ItemState::Succeeded)
        .await;
    let ids = json!({"unlisted": [turn.to_string(), parent.to_string()]});
    harness.provider.push(script_round("sibling", ids));
    harness.provider.push(text_round("third"));
    let sibling = try_submit(&handle, turn_lane(TurnPayload::Regenerate { turn }))
        .await
        .expect("regenerate");
    harness
        .wait_item(sibling, |state| state == &ItemState::Succeeded)
        .await;

    let events = events(&handle).await;
    let parents = parents(&events);
    assert!(
        parents
            .iter()
            .skip(1)
            .all(|end| end.status == ToolStatus::Ok)
    );
    let output = parents[1].output.as_ref().expect("listing");
    let blobs = harness.blob_port();
    let bytes = blobs.read_prefix(output, 64 * 1024).await.expect("read");
    assert_eq!(
        String::from_utf8(bytes.expect("stored")).expect("text"),
        concat!(
            "script Ended(Error) Some(4)\n",
            "0 read Ended(Ok) true None\n",
            "1 read Ended(Ok) true None\n",
            "2 read Ended(Ok) true None\n",
            "3 absent Ended(NotPermitted) false None\n",
            "pages 2\n"
        )
    );
}
