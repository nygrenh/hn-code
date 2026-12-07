//! Workspace-lane intents and the projection of the worktree and its actions.

use event_records::{
    ExtList, GitRev, WorkspaceAction as RecordAction, WorkspaceActionFinished,
    WorkspaceActionStarted, WorkspaceOutcome as RecordOutcome, WorkspacePrepared,
};
use hn_code_client_state::view::{
    ApplyTarget, ClientEvent, Intent, IntentFailure, IntentStatus, ItemKind, Mutation,
    OutputSource, SessionChange, WorkspaceAction, WorkspaceActionState, WorkspaceOutcome,
};
use id_base::{AttemptId, ItemId, ProjectId, ToolCallId};
use protocol::{ClientBody, OutputStream as WireStream};

use crate::common::{Harness, PROJECT, events, master, qsession, sends, session_changes, statuses};
use crate::tool_events::{blob, feed, output, running_turn};

const ITEM: ItemId = ItemId::from_bytes([70; 16]);
const REV_A: &str = "0123456789abcdef0123456789abcdef01234567";
const REV_B: &str = "89abcdef0123456789abcdef0123456789abcdef";

fn prepared(project: ProjectId) -> event_records::EventBody {
    WorkspacePrepared {
        project_id: project,
        branch: "hn-code/session-1".try_into().unwrap(),
        base_revision: GitRev::new(REV_A).unwrap(),
        attempt_id: AttemptId::from_bytes([71; 16]),
        ext: ExtList::empty(),
    }
    .into()
}

fn action_started() -> event_records::EventBody {
    WorkspaceActionStarted {
        item_id: ITEM,
        action: RecordAction::Execute,
        attempt_id: AttemptId::from_bytes([72; 16]),
        summary: "cargo fmt".try_into().unwrap(),
        ext: ExtList::empty(),
    }
    .into()
}

fn action_finished(action: RecordAction) -> event_records::EventBody {
    WorkspaceActionFinished {
        item_id: ITEM,
        action,
        outcome: RecordOutcome::Succeeded,
        failure_class: None,
        exit_code: Some(0),
        revision_before: Some(GitRev::new(REV_A).unwrap()),
        revision_after: Some(GitRev::new(REV_B).unwrap()),
        output: Some(blob(8)),
        output_preview: "formatted".try_into().unwrap(),
        diff: None,
        duration_ms: 30,
        effects: None,
        ext: ExtList::empty(),
    }
    .into()
}

#[test]
fn execute_commit_and_apply_enqueue_keyed_workspace_items() {
    let mut harness = Harness::ready();
    let (_, execute) = harness.intent(Intent::Mutate(Mutation::Execute {
        session: qsession(),
        argv: vec![String::from("cargo"), String::from("fmt")],
        cwd: String::from("crates"),
        timeout_s: 60,
    }));
    let (_, commit) = harness.intent(Intent::Mutate(Mutation::Commit {
        session: qsession(),
        message: String::from("format"),
    }));
    let (_, apply) = harness.intent(Intent::Mutate(Mutation::Apply {
        session: qsession(),
        target: ApplyTarget::Branch(String::from("main")),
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
    assert!(sends(&commit).iter().any(|frame| matches!(
        &frame.body,
        ClientBody::EnqueueCommit(body) if body.item.message == "format"
    )));
    assert!(sends(&apply).iter().any(|frame| matches!(
        &frame.body,
        ClientBody::EnqueueApply(body)
            if body.item.target == protocol::ApplyTarget::Branch(String::from("main"))
    )));
    let kinds: Vec<_> = harness
        .state
        .outbox(master())
        .into_iter()
        .map(|row| row.item_kind)
        .collect();
    assert_eq!(
        kinds,
        [
            Some(ItemKind::Execute),
            Some(ItemKind::Commit),
            Some(ItemKind::Apply)
        ]
    );
    let keys: std::collections::BTreeSet<_> = harness
        .state
        .outbox(master())
        .into_iter()
        .map(|row| row.idempotency_key)
        .collect();
    assert_eq!(keys.len(), 3, "each change has its own key");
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
fn worktree_and_workspace_action_project_with_live_output_and_result() {
    let (mut harness, sub, mut chain) = running_turn();
    let effects = feed(&mut harness, sub, vec![chain.event(prepared(PROJECT))]);
    assert!(session_changes(&effects).contains(&&SessionChange::WorkspacePrepared));
    let view = harness.session_view();
    let workspace = view.workspace.as_ref().unwrap();
    assert_eq!(workspace.branch, "hn-code/session-1");
    assert_eq!(workspace.base_revision, REV_A);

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
    assert_eq!(action.action, WorkspaceAction::Execute);
    assert_eq!(action.summary, "cargo fmt");
    let WorkspaceActionState::Running(live) = &action.state else {
        panic!("running action");
    };
    assert_eq!(live.stdout.data, b"fmt ok");

    let effects = feed(
        &mut harness,
        sub,
        vec![chain.event(action_finished(RecordAction::Execute))],
    );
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
    assert_eq!(result.revision_after.as_deref(), Some(REV_B));
    assert_eq!(result.output_preview, "formatted");
}

#[test]
fn finishing_an_action_that_never_started_is_an_integrity_failure() {
    let (mut harness, sub, mut chain) = running_turn();
    let effects = feed(
        &mut harness,
        sub,
        vec![chain.event(action_finished(RecordAction::Commit))],
    );
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::IntegrityFailed { .. }))
    );
}

#[test]
fn preparing_a_worktree_of_another_project_is_an_integrity_failure() {
    let (mut harness, sub, mut chain) = running_turn();
    let effects = feed(
        &mut harness,
        sub,
        vec![chain.event(prepared(ProjectId::from_bytes([99; 16])))],
    );
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::IntegrityFailed { .. }))
    );
}
