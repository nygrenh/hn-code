//! What a script may read of earlier calls.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use agent::{ChatMessage, Effect};
use serde_json::json;
use session::re_exports::{Content, ToolStatus};
use turn_engine::ContextBudget;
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
async fn a_script_finds_the_calls_of_ancestor_scripts_and_never_a_sibling_branchs() {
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
        .push(script_round("list", json!({"list": true})));
    harness.provider.push(text_round("second"));
    let second = enqueue(&handle, "list").await;
    harness
        .wait_item(second, |state| state == &ItemState::Succeeded)
        .await;
    let ids = json!({"unlisted": parent.to_string()});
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
            "script Ended(Error) false\n",
            "absent Ended(NotPermitted) false 0\n",
            "read Ended(Ok) true 0\n",
            "read Ended(Ok) true 0\n",
        )
    );
}

/// Its ids are gone from the request, so only a search can find the calls of the old turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_script_finds_the_calls_of_a_turn_that_left_the_context() {
    let scripts = vec![
        script_round("many", json!([["read", "{}"]])),
        text_round("first"),
        script_round("list", json!({"list": true})),
        text_round("second"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![tool("read", Effect::ReadWorkspace, Act::Reply)]);
    let models = Arc::get_mut(&mut harness.models).expect("not shared yet");
    models.budget = ContextBudget::new(5000);
    let (handle, _exit) = harness.start().await;
    for text in ["long ".repeat(800), "next".to_owned()] {
        let item = enqueue(&handle, &text).await;
        harness
            .wait_item(item, |state| state == &ItemState::Succeeded)
            .await;
    }
    let requests = harness.provider.requests.lock().expect("lock").clone();
    let last = requests.last().expect("request");
    assert!(!format!("{:?}", last.messages()).contains("many"));
    let recorded = events(&handle).await;
    let listed = parents(&recorded)[1].output_preview.as_str();
    assert_eq!(listed, "script Ended(Ok) false\nread Ended(Ok) true 0\n");
}

/// The arguments are a blob then, so the next turn reads them from the disk.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_script_is_sent_back_exactly_after_a_restart_and_keeps_its_subject() {
    let code = json!({"list": true, "text": "\"é\" line\n".repeat(20_000)});
    let sent = json!({"code": code.to_string()}).to_string();
    let scripts = vec![script_round("long", code), text_round("first")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![tool("read", Effect::ReadWorkspace, Act::Reply)]);
    let (handle, _exit) = harness.start().await;
    let first = enqueue(&handle, "one").await;
    harness
        .wait_item(first, |state| state == &ItemState::Succeeded)
        .await;
    harness.crash().await;

    let (handle, _exit) = harness.start().await;
    harness
        .provider
        .push(script_round("short", json!({"subjects": true})));
    harness.provider.push(text_round("second"));
    let second = enqueue(&handle, "two").await;
    harness
        .wait_item(second, |state| state == &ItemState::Succeeded)
        .await;
    let requests = harness.provider.requests.lock().expect("lock").clone();
    assert_eq!(requests.len(), 4);
    for request in requests.iter().skip(1) {
        let args = request.messages().iter().find_map(|message| match message {
            ChatMessage::Assistant { tool_calls, .. } => tool_calls.first(),
            _ => None,
        });
        assert!(args.expect("the script").arguments().as_str() == sent);
    }
    let recorded = events(&handle).await;
    let subject = parents(&recorded)[1].output_preview.as_str();
    assert!(
        subject.starts_with(r#"{"list":true,"text":"\"é\" line"#),
        "{subject}"
    );
}
