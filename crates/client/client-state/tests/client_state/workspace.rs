//! Workspace-lane intents and the projection of their actions.

use event_records::{
    ExtList, WorkspaceActionFinished, WorkspaceActionStarted, WorkspaceOutcome as RecordOutcome,
};
use hn_code_client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentStatus, ItemKind, Mutation, OutputSource,
    SessionChange, WorkspaceActionState, WorkspaceOutcome,
};
use id_base::{AttemptId, ItemId, ToolCallId};
use protocol::{ClientBody, OutputStream as WireStream};

use crate::common::{Harness, events, master, qsession, sends, session_changes, statuses};
use crate::tool_events::{blob, feed, output, running_turn};

const ITEM: ItemId = ItemId::from_bytes([70; 16]);

fn action_started() -> event_records::EventBody {
    WorkspaceActionStarted {
        item_id: ITEM,
        attempt_id: AttemptId::from_bytes([72; 16]),
        summary: "cargo fmt".try_into().unwrap(),
        ext: ExtList::empty(),
    }
    .into()
}

fn action_finished() -> event_records::EventBody {
    WorkspaceActionFinished {
        item_id: ITEM,
        outcome: RecordOutcome::Succeeded,
        failure_class: None,
        exit_code: Some(0),
        output: Some(blob(8)),
        output_preview: "formatted".try_into().unwrap(),
        duration_ms: 30,
        effects: None,
        ext: ExtList::empty(),
    }
    .into()
}

#[test]
fn execute_enqueues_a_keyed_workspace_item() {
    let mut harness = Harness::ready();
    let (_, execute) = harness.intent(Intent::Mutate(Mutation::Execute {
        session: qsession(),
        argv: vec![String::from("cargo"), String::from("fmt")],
        cwd: String::from("crates"),
        timeout_s: 60,
    }));
    let execute_sent = sends(&execute)
        .into_iter()
        .find_map(|frame| match &frame.body {
            ClientBody::EnqueueExecute(body) => Some(body.clone()),
            _ => None,
        })
        .expect("execute sent");
    assert_eq!(execute_sent.item.argv, ["cargo", "fmt"]);
    assert_eq!(execute_sent.item.cwd, "crates");
    assert_eq!(execute_sent.item.timeout_s, 60);
    let kinds: Vec<_> = harness
        .state
        .outbox(master())
        .into_iter()
        .map(|row| row.item_kind)
        .collect();
    assert_eq!(kinds, [Some(ItemKind::Execute)]);
}

#[test]
fn execute_with_an_absolute_cwd_is_refused_locally() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Mutate(Mutation::Execute {
        session: qsession(),
        argv: vec![String::from("ls")],
        cwd: String::from("/etc"),
        timeout_s: 60,
    }));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::InvalidRequest {
            field: String::from("cwd")
        })]
    );
    assert!(sends(&effects).is_empty());
}

#[test]
fn workspace_action_projects_with_live_output_and_result() {
    let (mut harness, sub, mut chain) = running_turn();
    feed(&mut harness, sub, vec![chain.event(action_started())]);
    // Execute output streams under the item's id.
    let call = ToolCallId::from_bytes(ITEM.into_bytes());
    let effects = harness.push(sub, output(call, WireStream::STDOUT, 0, b"fmt ok"));
    assert!(matches!(
        session_changes(&effects).as_slice(),
        [SessionChange::Output { source: OutputSource::WorkspaceAction(item), .. }] if *item == ITEM
    ));
    let view = harness.session_view();
    let action = view.workspace_action(ITEM).unwrap();
    assert_eq!(action.summary, "cargo fmt");
    let WorkspaceActionState::Running(live) = &action.state else {
        panic!("running action");
    };
    assert_eq!(live.stdout.data, b"fmt ok");

    let effects = feed(&mut harness, sub, vec![chain.event(action_finished())]);
    assert!(
        session_changes(&effects).contains(&&SessionChange::WorkspaceActionFinished {
            item: ITEM,
            outcome: WorkspaceOutcome::Succeeded,
        })
    );
    let view = harness.session_view();
    let WorkspaceActionState::Finished(result) = &view.workspace_action(ITEM).unwrap().state else {
        panic!("finished action");
    };
    assert_eq!(result.output_preview, "formatted");
}

#[test]
fn finishing_an_action_that_never_started_is_an_integrity_failure() {
    let (mut harness, sub, mut chain) = running_turn();
    let effects = feed(&mut harness, sub, vec![chain.event(action_finished())]);
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::IntegrityFailed { .. }))
    );
}
