//! Completion atomicity: the terminal state and the finish event, both or neither.
use crate::support::command_payload;
use event_records::{BoundedText, EventKind, EventSeq, RecoveryReason};
use session::{
    Completion, CompletionPath, PlannedCommit, RecoveryInput, SessionDb, StopOrigin,
    WorkspaceActionEnd, WorkspaceActionFinished, WorkspaceEnd,
    re_exports::{AttemptId, ItemId},
};
use storage_base::SqliteDb;
use work_queue::{FailureClass, InterruptReason, StateKind, StopScope};

use crate::support::{Fixture, at, turn_payload};

/// Aborts any update that moves an item out of the executing states.
async fn install_failure(raw: &SqliteDb) {
    sqlx::query!(
        "CREATE TRIGGER fail_terminal BEFORE UPDATE OF state ON work_items
         WHEN NEW.state NOT IN ('queued','running','stopping')
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END"
    )
    .execute(raw.pool())
    .await
    .expect("install trigger");
}

async fn remove_failure(raw: &SqliteDb) {
    sqlx::query!("DROP TRIGGER IF EXISTS fail_terminal")
        .execute(raw.pool())
        .await
        .expect("remove trigger");
}

async fn kinds(fixture: &Fixture) -> Vec<EventKind> {
    let page = fixture
        .db
        .read_events(EventSeq::FIRST, 1 << 24)
        .await
        .expect("read");
    page.records.iter().map(|r| r.record().kind()).collect()
}

/// Fails the plan's commit and finds neither half, then commits it and finds both.
async fn assert_both_or_neither(
    fixture: &mut Fixture,
    plan: PlannedCommit,
    item: ItemId,
    state: StateKind,
    end: EventKind,
) {
    let raw = fixture.raw().await;
    let before = fixture.db.load().await.expect("load");
    let events = kinds(fixture).await;
    install_failure(&raw).await;
    fixture.commit_err(plan.clone()).await;
    assert_eq!(kinds(fixture).await, events, "no finish event");
    assert_eq!(fixture.db.load().await.expect("load"), before);
    let row = fixture.db.work_item(item).await.expect("read").unwrap();
    assert!(!row.state().is_terminal(), "no terminal state");

    remove_failure(&raw).await;
    raw.close().await;
    fixture.commit(plan).await;
    assert!(kinds(fixture).await.contains(&end), "the finish event");
    let row = fixture.db.work_item(item).await.expect("read").unwrap();
    assert_eq!(row.state().kind(), state);
    fixture.assert_reloads().await;
}

fn completion_plan(fixture: &mut Fixture, completion: Completion) -> PlannedCommit {
    fixture
        .session
        .complete_turn(completion, &mut fixture.ids)
        .unwrap()
}

/// Stops the running turn and returns its origin.
async fn stop(fixture: &mut Fixture) -> StopOrigin {
    let stop_item = fixture.item_id();
    let by = fixture.by();
    let plan = fixture
        .session
        .stop(
            stop_item,
            StopScope::RunningTurn,
            by,
            None,
            &mut fixture.ids,
        )
        .unwrap();
    fixture.commit(plan).await;
    StopOrigin {
        stop_item,
        by: by.by,
    }
}

#[tokio::test]
async fn a_completed_turn_is_atomic() {
    let mut fixture = Fixture::new().await;
    let (item, _) = fixture.start_turn().await;
    let completion = fixture.completion(item, CompletionPath::Completed);
    let plan = completion_plan(&mut fixture, completion);
    assert_both_or_neither(
        &mut fixture,
        plan,
        item,
        StateKind::Succeeded,
        EventKind::TURN_FINISHED,
    )
    .await;
}

#[tokio::test]
async fn a_failed_turn_is_atomic() {
    let mut fixture = Fixture::new().await;
    let (item, _) = fixture.start_turn().await;
    let path = CompletionPath::Failed {
        class: FailureClass::ProviderUnavailable,
        message: None,
        detail: None,
    };
    let completion = fixture.completion(item, path);
    let plan = completion_plan(&mut fixture, completion);
    assert_both_or_neither(
        &mut fixture,
        plan,
        item,
        StateKind::Failed,
        EventKind::TURN_FINISHED,
    )
    .await;
}

#[tokio::test]
async fn a_cut_off_turn_is_atomic_and_rebuilds() {
    let mut fixture = Fixture::new().await;
    let (item, _) = fixture.start_turn().await;
    let path = CompletionPath::CutOff {
        cut: event_records::ReplyCut::OutputLimit {
            output_tokens: 8_192,
            reasoning_tokens: 8_192,
            limit: event_records::OutputLimit::ContextWindow { tokens: 262_144 },
        },
    };
    let completion = fixture.completion(item, path);
    let plan = completion_plan(&mut fixture, completion);
    assert_both_or_neither(
        &mut fixture,
        plan,
        item,
        StateKind::Failed,
        EventKind::TURN_FINISHED,
    )
    .await;
    let snapshot = fixture.db.load().await.unwrap();
    assert_eq!(snapshot.turns[0].state, session::TurnState::CutOff);
    crate::rebuild::assert_rebuild_matches(&fixture).await;
}

#[tokio::test]
async fn a_stopped_turn_is_atomic() {
    let mut fixture = Fixture::new().await;
    let (item, _) = fixture.start_turn().await;
    let origin = stop(&mut fixture).await;
    let path = CompletionPath::Stopped {
        drain_timeout: false,
    };
    let mut completion = fixture.completion(item, path);
    completion.stop = Some(origin);
    let plan = completion_plan(&mut fixture, completion);
    assert_both_or_neither(
        &mut fixture,
        plan,
        item,
        StateKind::Stopped,
        EventKind::TURN_FINISHED,
    )
    .await;
}

#[tokio::test]
async fn a_drain_timeout_is_atomic() {
    let mut fixture = Fixture::new().await;
    let (item, _) = fixture.start_turn().await;
    let origin = stop(&mut fixture).await;
    let path = CompletionPath::Stopped {
        drain_timeout: true,
    };
    let mut completion = fixture.completion(item, path);
    completion.stop = Some(origin);
    let plan = completion_plan(&mut fixture, completion);
    assert_both_or_neither(
        &mut fixture,
        plan,
        item,
        StateKind::Stopped,
        EventKind::TURN_FINISHED,
    )
    .await;
}

#[tokio::test]
async fn an_interrupted_turn_is_atomic() {
    let mut fixture = Fixture::new().await;
    let (item, _) = fixture.start_turn().await;
    let input = RecoveryInput {
        reason: InterruptReason::Crash,
        recovery_reason: RecoveryReason::Crash,
        prior_fence: 1,
        attempts: Vec::new(),
        spools: Vec::new(),
        at: at(100),
    };
    let plan = fixture.session.recover(&input, &mut fixture.ids).unwrap();
    assert_both_or_neither(
        &mut fixture,
        plan,
        item,
        StateKind::Interrupted,
        EventKind::TURN_FINISHED,
    )
    .await;
}

async fn workspace_item(fixture: &mut Fixture) -> ItemId {
    let item = fixture.enqueue(command_payload()).await;
    let at = fixture.now();
    let plan = fixture
        .session
        .claim_workspace_action(
            item,
            AttemptId::from_bytes([7; 16]),
            BoundedText::new("make").unwrap(),
            at,
            &mut fixture.ids,
        )
        .unwrap();
    fixture.commit(plan).await;
    item
}

fn action_end(item: ItemId, end: WorkspaceActionEnd) -> WorkspaceActionFinished {
    WorkspaceActionFinished {
        item_id: item,
        end,
        exit_code: Some(0),
        output: None,
        output_preview: BoundedText::default(),
        duration_ms: 1,
    }
}

#[tokio::test]
async fn workspace_success_and_failure_are_atomic() {
    let ends = [
        (WorkspaceActionEnd::Succeeded, StateKind::Succeeded),
        (
            WorkspaceActionEnd::Failed {
                class: FailureClass::WorkspaceError,
            },
            StateKind::Failed,
        ),
    ];
    for (end, state) in ends {
        let mut fixture = Fixture::new().await;
        let item = workspace_item(&mut fixture).await;
        let at = fixture.now();
        let event = action_end(item, end);
        let plan = fixture
            .session
            .finish_workspace_action(WorkspaceEnd { event, stop: None }, at, &mut fixture.ids)
            .unwrap();
        assert_both_or_neither(
            &mut fixture,
            plan,
            item,
            state,
            EventKind::WORKSPACE_ACTION_FINISHED,
        )
        .await;
        assert!(fixture.db.load().await.unwrap().attempts.is_empty());
    }
}

#[tokio::test]
async fn a_stopped_workspace_action_is_atomic() {
    let mut fixture = Fixture::new().await;
    let item = workspace_item(&mut fixture).await;
    let stop_item = fixture.item_id();
    let by = fixture.by();
    let plan = fixture
        .session
        .stop(stop_item, StopScope::Item(item), by, None, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
    let end = WorkspaceEnd {
        event: action_end(item, WorkspaceActionEnd::Stopped),
        stop: Some(StopOrigin {
            stop_item,
            by: by.by,
        }),
    };
    let at = fixture.now();
    let plan = fixture
        .session
        .finish_workspace_action(end, at, &mut fixture.ids)
        .unwrap();
    assert_both_or_neither(
        &mut fixture,
        plan,
        item,
        StateKind::Stopped,
        EventKind::WORKSPACE_ACTION_FINISHED,
    )
    .await;
}

#[tokio::test]
async fn an_interrupted_workspace_action_is_atomic_and_keeps_its_effects() {
    let mut fixture = Fixture::new().await;
    let item = workspace_item(&mut fixture).await;
    let attempts = fixture.db.load().await.unwrap().attempts;
    let input = RecoveryInput {
        reason: InterruptReason::Crash,
        recovery_reason: RecoveryReason::Crash,
        prior_fence: 1,
        attempts,
        spools: Vec::new(),
        at: at(100),
    };
    let plan = fixture.session.recover(&input, &mut fixture.ids).unwrap();
    assert_both_or_neither(
        &mut fixture,
        plan,
        item,
        StateKind::Interrupted,
        EventKind::WORKSPACE_ACTION_FINISHED,
    )
    .await;
    assert!(fixture.db.load().await.unwrap().attempts.is_empty());
}

#[tokio::test]
async fn queued_items_survive_a_failed_completion_commit() {
    let mut fixture = Fixture::new().await;
    let (item, _) = fixture.start_turn().await;
    let queued = fixture.enqueue(turn_payload()).await;
    let completion = fixture.completion(item, CompletionPath::Completed);
    let plan = completion_plan(&mut fixture, completion);
    assert_both_or_neither(
        &mut fixture,
        plan,
        item,
        StateKind::Succeeded,
        EventKind::TURN_FINISHED,
    )
    .await;
    let row = fixture.db.work_item(queued).await.unwrap().unwrap();
    assert_eq!(row.state().kind(), StateKind::Queued);
}

#[tokio::test]
async fn unsuccessful_turns_retain_effects_of_completed_children() {
    for stopped in [false, true] {
        let mut fixture = Fixture::new().await;
        let (item, turn) = fixture.start_turn().await;
        let round = fixture.open_round(turn).await;
        let approval = fixture.pending_approval(turn, round, 1).await;
        let by = fixture.by();
        let plan = fixture
            .session
            .respond_approval(
                approval,
                &session::ApprovalDecision::Approve { remember: None },
                by,
                None,
                &mut fixture.ids,
            )
            .unwrap();
        fixture.commit(plan).await;
        let call = session::re_exports::ToolCallId::from_bytes([1; 16]);
        fixture.start_tool(turn, call, 1).await;
        fixture
            .finish_tool(turn, call, event_records::ToolStatus::Ok)
            .await;
        fixture.finish_parent(turn).await;

        let (path, stop_origin) = if stopped {
            (
                CompletionPath::Stopped {
                    drain_timeout: false,
                },
                Some(stop(&mut fixture).await),
            )
        } else {
            (
                CompletionPath::Failed {
                    class: FailureClass::ProviderUnavailable,
                    message: None,
                    detail: None,
                },
                None,
            )
        };
        let mut completion = fixture.completion(item, path);
        completion.stop = stop_origin;
        let plan = completion_plan(&mut fixture, completion);
        fixture.commit(plan).await;
        let snapshot = fixture.db.load().await.unwrap();
        assert_eq!(
            snapshot.turns[0].ending_effects,
            Some(work_queue::Effects::Possible)
        );
        fixture.assert_reloads().await;
        crate::rebuild::assert_rebuild_matches(&fixture).await;
    }
}
