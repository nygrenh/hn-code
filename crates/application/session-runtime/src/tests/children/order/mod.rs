//! Conflicting children start in admission order.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::{ChatMessage, Effect};
use runtime_base::CancellationToken;
use serde_json::json;
use session::{
    ToolDecision,
    re_exports::{AttemptId, ItemId, Mode, ProfileId, ToolCallId, ToolStatus, TurnId},
};
use tokio::time::timeout;
use turn_engine::{ContextBudget, TurnFact, TurnPort};
use work_queue::{ItemState, ProfileChoice, SetPolicy, StateKind, TimeoutChoice, TurnPayload};

use super::super::{
    branches::{try_submit, turn_lane},
    fixtures::{
        Act, Harness, Step, WAIT, config, enqueue, events, finished, script_round, text_round,
    },
};
use super::{allow_writes, children, completed_at, requested, started_at, tool};
use crate::SessionHandle;
use crate::{
    port::{ActorTurnPort, ChildMessage, ChildRequest, TurnPortParts},
    project_folder::{ChangeRecorder, FolderLock},
};

#[tokio::test(flavor = "multi_thread")]
async fn conflicting_children_run_in_admission_order_and_reads_between_writes_share() {
    let names = [
        "read", "read", "write", "read", "write", "write", "read", "read",
    ];
    let code: Vec<_> = names.iter().map(|name| json!([name, "{}"])).collect();
    let scripts = vec![script_round("mixed", json!(code)), text_round("done")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let act = Act::Take(Duration::from_millis(5));
    harness.with_tools(vec![
        tool("read", Effect::ReadWorkspace, act.clone()),
        tool("write", Effect::WriteWorkspace, act),
    ]);
    let (handle, _exit) = harness.start().await;
    allow_writes(&harness, &handle).await;
    let item = enqueue(&handle, "mixed").await;
    harness
        .wait_item(item, |state| state == &ItemState::Succeeded)
        .await;
    let events = events(&handle).await;
    assert!(
        children(&events)
            .iter()
            .all(|child| child.status == ToolStatus::Ok)
    );
    let calls: Vec<_> = requested(&events)
        .iter()
        .map(|request| (request.tool_call_id, request.tool_name.as_str() == "write"))
        .collect();
    assert_eq!(calls.len(), names.len());
    for (index, (later, writes)) in calls.iter().enumerate() {
        for (earlier, wrote) in &calls[..index] {
            if *writes || *wrote {
                assert!(
                    completed_at(&events, *earlier) < started_at(&events, *later),
                    "child {index} overtook a conflicting one"
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_system_prompt_ends_with_the_script_tools_text_for_the_mode() {
    let mut harness = Harness::new(vec![text_round("done")], config(|_| {})).await;
    harness.with_tools(vec![tool("read", Effect::ReadWorkspace, Act::Reply)]);
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "hello").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let requests = harness.provider.requests.lock().expect("lock").clone();
    let system = requests[0].system().expect("system prompt").to_owned();
    assert!(system.ends_with("callable: read"), "{system}");
    let folder = "Commands start there and tool paths are relative to it; \
                  prefer relative paths, and there is no need to `cd` to it.\n";
    let (before, _) = system.split_once(folder).expect("folder advice");
    let named = before.lines().last().expect("folder line");
    assert!(named.starts_with("Current working directory: /"), "{named}");
}

async fn set_mode(harness: &Harness, handle: &SessionHandle, mode: Mode) {
    let policy = SetPolicy::new(
        Some(mode),
        ProfileChoice::Keep,
        TimeoutChoice::Keep,
        Vec::new(),
    )
    .expect("policy");
    let item = try_submit(handle, turn_lane(TurnPayload::SetPolicy(policy)))
        .await
        .expect("mode enqueued");
    harness.wait_item(item, ItemState::is_terminal).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_system_prompt_changes_only_with_the_mode() {
    let turn = || {
        [
            script_round("read", json!(["read", "{}"])),
            text_round("ok"),
        ]
    };
    let scripts = [turn(), turn(), turn(), turn()].concat();
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    harness.with_tools(vec![
        tool("read", Effect::ReadWorkspace, Act::Reply),
        tool("write", Effect::WriteWorkspace, Act::Reply),
    ]);
    let (handle, _exit) = harness.start().await;
    for index in 0..4 {
        if index == 2 {
            set_mode(&harness, &handle, Mode::Ask).await;
        }
        let item = enqueue(&handle, "go").await;
        harness.wait_item(item, ItemState::is_terminal).await;
    }
    let requests = harness.provider.requests.lock().expect("lock").clone();
    let systems: Vec<_> = requests
        .iter()
        .map(|r| r.system().expect("system"))
        .collect();
    assert_eq!(systems.len(), 8);
    assert!(systems[..4].iter().all(|system| *system == systems[0]));
    assert!(systems[4..].iter().all(|system| *system == systems[4]));
    assert!(
        systems[0].ends_with("callable: read,write"),
        "{}",
        systems[0]
    );
    assert!(systems[4].ends_with("callable: read"), "{}", systems[4]);
}

/// The failed parent is too large for the next request, so only its direct read has it.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_learns_how_a_parent_left_out_of_its_context_ended() {
    let refused = vec![Step::Fail(agent::ErrorKind::InvalidRequest, "no")];
    let scripts = vec![refused, text_round("ok")];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let models = Arc::get_mut(&mut harness.models).expect("not shared yet");
    models.budget = ContextBudget::new(5000);
    let (handle, _exit) = harness.start().await;
    let failed = enqueue(&handle, &"long ".repeat(800)).await;
    let row = harness.wait_item(failed, ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), StateKind::Failed);
    let turn = finished(&events(&handle).await)[0].turn_id;
    let next = enqueue(&handle, "two").await;
    let row = harness.wait_item(next, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let requests = harness.provider.requests.lock().expect("lock").clone();
    let sent: String = requests[1]
        .messages()
        .iter()
        .filter_map(|message| match message {
            ChatMessage::User { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        sent.contains(&format!("the previous turn {turn} failed")),
        "{sent}"
    );
    assert!(!sent.contains("long long"), "the parent itself is left out");
}

/// Acknowledges every commit, as an actor that accepts all of them.
fn accept_all(mut requests: tokio::sync::mpsc::Receiver<ChildMessage>) {
    tokio::spawn(async move {
        while let Some(message) = requests.recv().await {
            if let ChildRequest::Commit(_, reply) = message.request {
                let _gone = reply.send(Ok(()));
            }
        }
    });
}

#[tokio::test]
async fn a_later_write_that_starts_first_waits_for_the_earlier_read() {
    let harness = Harness::new(Vec::new(), config(|_| {})).await;
    let ports = harness.ports();
    let parts = *harness.config.parts();
    let (requests, receiver) = tokio::sync::mpsc::channel(8);
    accept_all(receiver);
    let cancel = CancellationToken::new();
    let port = ActorTurnPort::new(
        TurnPortParts {
            requests,
            db: Arc::from(harness.reader().await),
            live: Arc::new(crate::live::Live::new(16)),
            turn: TurnId::from_bytes([1; 16]),
            item: ItemId::from_bytes([1; 16]),
            profile: ProfileId::from_bytes([4; 16]),
            resources: ports.resources,
            operations: ports.operations,
            folder: FolderLock::new(WAIT),
            changes: Arc::new(ChangeRecorder::new(
                ports.tracker,
                &ports.project,
                ports.blocking,
                parts.workspace_op_deadline,
            )),
            environment: Arc::new(crate::BaselineEnvironment),
            spools: ports.spools,
            blobs: ports.blobs,
            store_deadline: parts.store_op_deadline,
            resource_wait: WAIT,
        },
        cancel.clone(),
    );
    let (read, write) = (
        ToolCallId::from_bytes([1; 16]),
        ToolCallId::from_bytes([2; 16]),
    );
    for (call, effect) in [
        (read, event_records::Effect::ReadWorkspace),
        (write, event_records::Effect::WriteWorkspace),
    ] {
        port.commit(request(call, effect)).await.expect("requested");
    }
    let mut writing = port.start_child(start(write), None, cancel.clone());
    tokio::select! {
        started = &mut writing => panic!("the write overtook the read: {started:?}"),
        () = tokio::time::sleep(Duration::from_millis(50)) => {}
    }
    timeout(WAIT, port.start_child(start(read), None, cancel))
        .await
        .expect("the read holds the first place")
        .expect("read started");
    port.commit(TurnFact::ToolCallCompleted {
        tool_call: read,
        status: ToolStatus::Ok,
        outcome: agent::ToolOutcome::new(agent::ToolStatus::Ok, "done"),
        duration: None,
        partial_effects: work_queue::Effects::None,
        child_digest: None,
        capture: None,
        store_manifest: None,
    })
    .await
    .expect("read completed");
    timeout(WAIT, writing)
        .await
        .expect("the write follows")
        .expect("write started");
}

fn request(tool_call: ToolCallId, effect: event_records::Effect) -> TurnFact {
    TurnFact::ToolCallRequested {
        tool_call,
        round: 1,
        origin: event_records::ToolOrigin::Script {
            parent: ToolCallId::from_bytes([9; 16]),
            ordinal: 0,
            line_hint: None,
        },
        subject: event_records::ToolSubject::Other(event_records::BoundedText::default()),
        tool_name: agent::ToolName::try_new("tool").expect("name"),
        effects: event_records::EffectSet::default().with(effect),
        args: agent::ToolArgs::try_new("{}").expect("args"),
        decision: ToolDecision::AutoAllowed,
        environment: None,
    }
}

fn start(tool_call: ToolCallId) -> TurnFact {
    TurnFact::ToolCallStarted {
        tool_call,
        attempt: AttemptId::from_bytes([1; 16]),
        deadline: WAIT,
        deadline_class: event_records::ToolDeadline::Native,
    }
}
