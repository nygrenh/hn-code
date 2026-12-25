//! Conflicting children start in admission order.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::{ChatMessage, Effect};
use id_base::ServerAddress;
use runtime_base::CancellationToken;
use serde_json::json;
use session::{
    ToolDecision,
    re_exports::{AttemptId, ItemId, Mode, SessionId, ToolCallId, ToolStatus, TurnId},
};
use tokio::time::timeout;
use turn_engine::{ContextBudget, TurnFact, TurnPort, WindowSource};
use work_queue::{ItemState, ProfileChoice, SetPolicy, StateKind, TimeoutChoice, TurnPayload};

use super::super::summaries::SUMMARY;
use super::super::{
    branches::{try_submit, turn_lane},
    fixtures::{
        Act, Harness, Step, WAIT, config, enqueue, events, finished, script_round, sent, text_round,
    },
};
use super::{allow_writes, children, completed_at, requested, started_at, tool};
use crate::SessionHandle;
use crate::{
    active_slot::ActiveSlot,
    port::{ActorTurnPort, ChildMessage, ChildRequest, TurnPortParts},
    project_folder::{ChangeRecorder, FolderLock},
    work_slots::WorkSlots,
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
async fn the_system_prompt_ends_with_the_script_tools_text() {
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

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_learns_how_a_parent_that_was_summarised_midway_ended() {
    let refused = vec![Step::Fail(agent::ErrorKind::InvalidRequest, "no")];
    let text = "long ".repeat(4_800);
    let long = script_round("c1", json!({"list": true, "text": text}));
    let scripts = vec![
        long,
        script_round("c2", json!({"list": true})),
        text_round(SUMMARY),
        refused,
        text_round("ok"),
    ];
    let mut harness = Harness::new(scripts, config(|_| {})).await;
    let models = Arc::get_mut(&mut harness.models).expect("not shared yet");
    models.budget = ContextBudget::of_window(12_000, WindowSource::User, 10_000);
    let (handle, _exit) = harness.start().await;
    let failed = enqueue(&handle, "one").await;
    let row = harness.wait_item(failed, ItemState::is_terminal).await;
    assert_eq!(row.state().kind(), StateKind::Failed);
    let next = enqueue(&handle, "two").await;
    let row = harness.wait_item(next, ItemState::is_terminal).await;
    assert_eq!(row.state(), &ItemState::Succeeded);
    let requests = harness.provider.requests.lock().expect("lock").clone();
    let sent = sent(&requests[4]);
    assert!(sent.contains("the previous turn failed"), "{sent}");
    assert!(sent.contains(SUMMARY) && !sent.contains("long long"));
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
    let project = Arc::new(crate::project_folder::LazyHandle::new(
        harness.folder(),
        ports.project.file_limits,
        ports.project.data_dir.clone(),
    ));
    let files = crate::script_files::ScriptFileAccess::new(
        project,
        &ports.project.scratch_dir,
        agent::FileAccess::ReadWrite,
        parts.script_files,
        ports.blocking.clone(),
    );
    let slot = ActiveSlot::new(Arc::clone(&ports.resources), SessionId::from_bytes([4; 16]));
    let share = slot.share(crate::WorkOrigin::Person).await.expect("free");
    let place = ports.resources.model_place(crate::ModelRequest::of_session(
        ServerAddress::of_url("http://localhost:1").expect("address"),
        SessionId::from_bytes([4; 16]),
        crate::ModelPurpose::Turn,
    ));
    let port = ActorTurnPort::new(
        TurnPortParts {
            slots: Arc::new(WorkSlots::new(
                slot,
                crate::WorkOrigin::Person,
                share,
                place,
            )),
            writer: None,
            requests,
            db: Arc::from(harness.reader().await),
            live: Arc::new(crate::live::Live::new(16)),
            turn: TurnId::from_bytes([1; 16]),
            item: ItemId::from_bytes([1; 16]),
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
            files,
            store_deadline: parts.store_op_deadline,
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
        seen_files: event_records::SeenFilesUpdate::Unchanged,
        plan: None,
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
