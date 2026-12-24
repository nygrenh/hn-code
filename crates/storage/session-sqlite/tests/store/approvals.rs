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
            environment: None,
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
    fixture.finish_parent(turn).await;
    fixture
        .complete(item, session::CompletionPath::Completed)
        .await;
    fixture.assert_reloads().await;
}

#[tokio::test]
async fn sibling_approvals_and_child_pages_survive_restore_and_rebuild() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let first = fixture.pending_approval(turn, round, 9).await;
    let second = fixture.pending_approval(turn, round, 2).await;
    let parent = fixture
        .db
        .read_scripts(turn, None, 60 * 1024)
        .await
        .unwrap()
        .rows[0]
        .tool_call_id;
    let first_page = fixture.db.read_children(parent, None, 6000).await.unwrap();
    assert_eq!(first_page.total, 2);
    assert_eq!(first_page.rows.len(), 1);
    let cursor = first_page.next.unwrap();
    let third = fixture.pending_approval(turn, round, 3).await;
    fixture.assert_reloads().await;
    let next = fixture
        .db
        .read_children(parent, Some(cursor), 6000)
        .await
        .unwrap();
    assert_eq!(next.total, 2);
    assert_eq!(next.rows.len(), 1);
    assert!(next.next.is_none());
    assert_eq!(
        fixture
            .db
            .read_children(parent, None, 60 * 1024)
            .await
            .unwrap()
            .total,
        3
    );
    assert_eq!(
        fixture
            .db
            .read_children(parent, None, 1)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidValue {
            field: "byte_limit"
        },
    );
    let mut invalid_cursor = cursor;
    invalid_cursor.parent = session::re_exports::ToolCallId::from_bytes([99; 16]);
    assert_eq!(
        fixture
            .db
            .read_children(parent, Some(invalid_cursor), 6000)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidValue { field: "cursor" },
    );

    let summary = fixture.db.load().await.unwrap().summary;
    assert_eq!(summary.pending_approval, Some(first));
    assert_eq!(summary.pending_approval_count, 3);
    let by = fixture.by();
    let plan = fixture
        .session
        .respond_approval(second, &APPROVE, by, None, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
    let summary = fixture.db.load().await.unwrap().summary;
    assert_eq!(summary.pending_approval, Some(first));
    assert_eq!(summary.pending_approval_count, 2);
    let children = fixture
        .db
        .read_children(parent, None, 60 * 1024)
        .await
        .unwrap();
    fixture
        .db
        .rebuild_projections(&fixture.lease)
        .await
        .unwrap();
    let rebuilt = fixture
        .db
        .read_children(parent, None, 60 * 1024)
        .await
        .unwrap();
    assert_eq!(children, rebuilt);
    assert_eq!(
        fixture
            .db
            .load()
            .await
            .unwrap()
            .summary
            .pending_approval_count,
        2
    );
    assert!(
        fixture
            .db
            .approval(third)
            .await
            .unwrap()
            .unwrap()
            .resolution
            .is_none()
    );
}

#[tokio::test]
async fn tampered_argument_identities_are_corrupt_and_rebuild_restores_them() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let approval = fixture.pending_approval(turn, round, 1).await;
    let parent = fixture
        .db
        .read_scripts(turn, None, 60 * 1024)
        .await
        .unwrap()
        .rows[0]
        .tool_call_id;
    let children = fixture
        .db
        .read_children(parent, None, 60 * 1024)
        .await
        .unwrap();
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE tool_calls SET args_digest = zeroblob(32) WHERE origin = 'script'")
        .execute(raw.pool())
        .await
        .unwrap();
    sqlx::query!("UPDATE approvals SET args_digest = zeroblob(32)")
        .execute(raw.pool())
        .await
        .unwrap();
    crate::support::assert_corrupt(
        fixture.db.read_children(parent, None, 60 * 1024).await,
        SessionEntity::ToolCall,
    );
    crate::support::assert_corrupt(fixture.db.approval(approval).await, SessionEntity::Approval);
    fixture
        .db
        .rebuild_projections(&fixture.lease)
        .await
        .unwrap();
    assert_eq!(
        fixture
            .db
            .read_children(parent, None, 60 * 1024)
            .await
            .unwrap(),
        children
    );
    assert!(fixture.db.approval(approval).await.unwrap().is_some());
}

#[tokio::test]
async fn a_captured_environment_survives_requested_started_completed_and_the_remembered_rule() {
    let environment = Some(integrity_base::EnvironmentIdentity::from_bytes([7; 32]));
    let effects = event_records::EffectSet::default().with(event_records::Effect::RunProcess);
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let decision = session::ToolDecision::NeedsApproval;
    let call = fixture
        .request_tool_with(turn, round, 1, effects, decision, |request| {
            request.tool_name = event_records::BoundedText::new("run_command").unwrap();
            request.environment = environment;
        })
        .await;
    let approval = session::re_exports::ApprovalId::from_bytes([1; 16]);
    fixture
        .event(session::ApprovalRequested {
            approval_id: approval,
            turn_id: turn,
            tool_call_id: call,
            tool_name: event_records::BoundedText::new("run_command").unwrap(),
            effects,
            args_preview: event_records::BoundedText::new("{}").unwrap(),
            args: None,
            args_digest: integrity_base::BlobDigest::of(b"{}"),
            args_size: 2,
            environment,
            remember_scopes: event_records::BoundedVec::new(vec![event_records::ApprovalScope {
                effect: event_records::Effect::RunProcess,
                matcher: event_records::Matcher::Any,
                pattern: event_records::BoundedText::new("").unwrap(),
            }])
            .unwrap(),
            timeout_at: None,
            proposed_diff: None,
        })
        .await;
    fixture.assert_reloads().await;
    let stored = fixture.db.approval(approval).await.unwrap().unwrap();
    assert_eq!(stored.environment, environment);

    let by = fixture.by();
    let approve = ApprovalDecision::Approve {
        remember: Some(AllowRuleSpec {
            tool: AllowRuleTool::new("run_command").unwrap(),
            effect: Effect::RunProcess,
            matcher: AllowMatcher::Any,
            environment,
        }),
    };
    let plan = fixture
        .session
        .respond_approval(approval, &approve, by, None, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
    let rules = fixture.db.load().await.unwrap().rules;
    assert_eq!(rules[0].rule.environment, environment);

    fixture
        .event(session::ToolCallStarted {
            turn_id: turn,
            tool_call_id: call,
            attempt_id: session::re_exports::AttemptId::from_bytes([1; 16]),
            deadline_ms: 1000,
            deadline_class: event_records::ToolDeadline::Native,
            environment,
        })
        .await;
    let mut completed = crate::support::tool_completed(turn, call, ToolStatus::Ok);
    completed.environment = environment;
    fixture.event(completed).await;

    let refused = fixture
        .request_tool_with(turn, round, 2, effects, decision, |request| {
            request.tool_name = event_records::BoundedText::new("run_command").unwrap();
            request.environment = environment;
            request.decision = session::ToolDecision::RuleAllowed(rules[0].rule.id);
        })
        .await;
    let mut changed = crate::support::tool_completed(turn, refused, ToolStatus::EnvironmentChanged);
    changed.environment = environment;
    changed.exit_code = None;
    changed.duration_ms = None;
    fixture.event(changed).await;
    fixture.assert_reloads().await;
}

#[tokio::test]
async fn the_schema_refuses_an_environment_on_a_rule_that_runs_no_process() {
    let fixture = Fixture::new().await;
    let raw = fixture.raw().await;
    let error = sqlx::query!(
        "INSERT INTO allow_rules (rule_id, tool_name, effect, matcher, pattern, added_seq,
           added_by_kind, environment)
         VALUES (zeroblob(16), 'edit', 'write_workspace', 'any', '', 1, 'master', zeroblob(32))"
    )
    .execute(raw.pool())
    .await
    .unwrap_err();
    assert!(error.to_string().contains("CHECK"), "{error}");
}

/// The largest diff summary the event can carry.
fn largest_diff() -> event_records::DiffSummary {
    let file = event_records::DiffFile {
        path: event_records::BoundedText::new("p".repeat(256)).unwrap(),
        change: event_records::FileChange::Modified,
        insertions: u32::MAX,
        deletions: u32::MAX,
    };
    event_records::DiffSummary {
        blob: event_records::BlobRef {
            digest: integrity_base::BlobDigest::of(b"diff"),
            size: 4,
            media_type: event_records::MediaType::new("text/x-diff").unwrap(),
        },
        files: event_records::BoundedVec::new(vec![file; 32]).unwrap(),
        files_total: u32::MAX,
        insertions: u32::MAX,
        deletions: u32::MAX,
    }
}

#[tokio::test]
async fn a_proposed_diff_is_read_back_whole_and_a_changed_one_is_corrupt() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let diff = largest_diff();
    let approval = fixture
        .pending_approval_with(turn, round, 1, |event| {
            event.proposed_diff = Some(diff.clone());
        })
        .await;
    fixture.assert_reloads().await;
    let stored = fixture.db.approval(approval).await.unwrap().unwrap();
    assert_eq!(stored.proposed_diff, Some(diff.clone()));

    let mut other = diff;
    other.blob.size += 1;
    let summary = serde_base::encode(&other).unwrap();
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE approvals SET diff_summary = ?1", summary)
        .execute(raw.pool())
        .await
        .expect("change");
    let error = fixture.db.approval(approval).await.unwrap_err();
    assert!(
        matches!(error.kind(), ErrorKind::Corrupt { .. }),
        "{error:?}"
    );
}
