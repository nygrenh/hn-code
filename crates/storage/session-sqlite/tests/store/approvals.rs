//! Approvals: first writer wins and Stop resolves in the same transaction.
use event_records::{ApprovalOutcome, ToolStatus};
use session::{
    ApprovalDecision, ApprovalResolution, ConflictCurrent, ErrorKind, SessionDb, SessionEntity,
    SessionStatus,
};
use work_queue::{AllowMatcher, AllowRuleSpec, AllowRuleTool, Effect, StateKind, StopScope};

use crate::support::Fixture;

const APPROVE: ApprovalDecision = ApprovalDecision::Approve { remember: None };

#[tokio::test]
async fn a_second_response_conflicts_with_the_first_outcome_in_the_plan() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let approval = fixture.pending_approval(turn, round, 1).await;
    let by = fixture.by();
    let plan = fixture
        .session
        .respond_approval(
            approval,
            &ApprovalDecision::Deny { reason: None },
            by,
            None,
            &mut fixture.ids,
        )
        .unwrap();
    fixture.commit(plan).await;
    fixture.assert_reloads().await;

    let second = fixture
        .session
        .respond_approval(approval, &APPROVE, by, None, &mut fixture.ids)
        .unwrap_err();
    assert_eq!(
        second.kind(),
        ErrorKind::Conflict {
            entity: SessionEntity::Approval,
            field: "state",
            current: ConflictCurrent::Approval(ApprovalOutcome::Denied),
        }
    );
}

#[tokio::test]
async fn a_second_response_conflicts_with_the_first_outcome_in_the_store() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let approval = fixture.pending_approval(turn, round, 1).await;
    let by = fixture.by();
    let plan = fixture
        .session
        .respond_approval(approval, &APPROVE, by, None, &mut fixture.ids)
        .unwrap();
    // Another writer resolves the row after this plan was made.
    let raw = fixture.raw().await;
    sqlx::query!(
        "UPDATE approvals SET state = 'timed_out', resolved_seq = 1, resolved_at = 1,
           resolved_by_kind = 'master'"
    )
    .execute(raw.pool())
    .await
    .expect("resolve");

    let error = fixture.commit_err(plan).await;
    assert_eq!(
        error.kind(),
        ErrorKind::Conflict {
            entity: SessionEntity::Approval,
            field: "state",
            current: ConflictCurrent::Approval(ApprovalOutcome::TimedOut),
        }
    );
    let stored = fixture.db.approval(approval).await.expect("read").unwrap();
    assert_eq!(stored.resolution, Some(ApprovalResolution::TimedOut));
}

#[tokio::test]
async fn stop_resolves_a_pending_approval_in_its_own_transaction() {
    let mut fixture = Fixture::new().await;
    let (item, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let approval = fixture.pending_approval(turn, round, 1).await;
    assert_eq!(
        fixture.db.load().await.unwrap().summary.status,
        SessionStatus::AwaitingApproval
    );
    assert_eq!(
        fixture.db.load().await.unwrap().summary.pending_approval,
        Some(approval)
    );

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
    let raw = fixture.raw().await;
    sqlx::query!(
        "CREATE TRIGGER fail_stop BEFORE INSERT ON stop_targets
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END"
    )
    .execute(raw.pool())
    .await
    .expect("install");
    fixture.commit_err(plan.clone()).await;
    let pending = fixture.db.approval(approval).await.unwrap().unwrap();
    assert_eq!(pending.resolution, None, "a failed Stop leaves it pending");
    sqlx::query!("DROP TRIGGER IF EXISTS fail_stop")
        .execute(raw.pool())
        .await
        .expect("remove");
    raw.close().await;

    fixture.commit(plan).await;
    let stored = fixture.db.approval(approval).await.unwrap().unwrap();
    assert_eq!(stored.resolution, Some(ApprovalResolution::CancelledByStop));
    assert!(stored.resolved_seq.is_some());
    let row = fixture.db.work_item(item).await.unwrap().unwrap();
    assert_eq!(row.state().kind(), StateKind::Stopping);
    let targets = fixture.db.stop_targets(stop_item).await.unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].item_id, item);
    assert_eq!(targets[0].prior, event_records::ItemState::Running);
    assert_eq!(targets[0].result, event_records::ItemState::Stopping);
    fixture.assert_reloads().await;
}

#[tokio::test]
async fn a_remembered_rule_commits_with_the_approval_that_names_it() {
    let mut fixture = Fixture::new().await;
    let (item, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let approval = fixture.pending_approval(turn, round, 1).await;
    let decision = ApprovalDecision::Approve {
        remember: Some(AllowRuleSpec {
            tool: AllowRuleTool::new("edit").unwrap(),
            effect: Effect::WriteWorkspace,
            matcher: AllowMatcher::Any,
        }),
    };
    let by = fixture.by();
    let plan = fixture
        .session
        .respond_approval(approval, &decision, by, None, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
    let snapshot = fixture.db.load().await.unwrap();
    assert_eq!(snapshot.rules.len(), 1);
    assert_eq!(
        fixture
            .db
            .approval(approval)
            .await
            .unwrap()
            .unwrap()
            .resolution,
        Some(ApprovalResolution::Approved {
            remember_rule_id: Some(snapshot.rules[0].rule.id)
        })
    );
    fixture.assert_reloads().await;

    let call = session::re_exports::ToolCallId::from_bytes([1; 16]);
    fixture.start_tool(turn, call, 1).await;
    fixture.assert_reloads().await;
    fixture.finish_tool(turn, call, ToolStatus::Ok).await;
    fixture
        .close_round(turn, round, event_records::FinishReason::ToolUse)
        .await;
    fixture
        .complete(item, session::CompletionPath::Completed)
        .await;
    fixture.assert_reloads().await;
}
