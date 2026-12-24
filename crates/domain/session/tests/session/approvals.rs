//! Approvals: first writer wins, Stop resolves, and rules are minted when remembered.

use event_records::{ApprovalOutcome, EventKind, ToolStatus};
use hn_code_session::{
    ApprovalDecision, ApprovalResolution, ApprovalState, ConflictCurrent, ErrorKind, SessionEntity,
    SessionStatus, ToolPhase, approval_digest,
    re_exports::{AllowMatcher, AllowRuleSpec, AllowRuleTool, ApprovalId, Effect},
};
use work_queue::StopScope;

use crate::{
    fixtures::{Harness, device},
    rows::kinds,
};

fn approve() -> ApprovalDecision {
    ApprovalDecision::Approve { remember: None }
}

fn pending() -> (Harness, ApprovalId) {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let approval = harness.pending_approval(turn, round, 1);
    (harness, approval)
}

fn respond(
    harness: &mut Harness,
    approval: ApprovalId,
    decision: &ApprovalDecision,
) -> Result<hn_code_session::PlannedCommit, hn_code_session::Error> {
    let by = harness.by();
    harness
        .session
        .respond_approval(approval, decision, by, None, &mut harness.ids)
}

#[test]
fn a_pending_approval_sets_the_status_and_blocks_the_call() {
    let (harness, approval) = pending();
    let summary = harness.session.summary().unwrap();
    assert_eq!(summary.status, SessionStatus::AwaitingApproval);
    assert_eq!(summary.pending_approval, Some(approval));
    let running = harness.session.state().running().unwrap();
    assert_eq!(running.pending_approval(), Some(approval));
}

#[test]
fn an_approved_call_may_start_and_the_wait_ends() {
    let (mut harness, approval) = pending();
    let plan = respond(&mut harness, approval, &approve()).unwrap();
    assert_eq!(kinds(plan.commit()), [EventKind::APPROVAL_RESOLVED]);
    harness.commit(plan);
    let running = harness.session.state().running().unwrap();
    assert_eq!(running.pending_approval(), None);
    let tool = running
        .tools()
        .values()
        .find(|tool| tool.parent.is_some())
        .unwrap();
    assert_eq!(tool.phase, ToolPhase::Approved);
    assert_eq!(
        harness.session.summary().unwrap().status,
        SessionStatus::Running
    );
    let turn = running.turn_id();
    let call = *running
        .tools()
        .iter()
        .find(|(_, tool)| tool.parent.is_some())
        .unwrap()
        .0;
    harness.start_tool(turn, call, 9);
    harness.finish_tool(turn, call, ToolStatus::Ok);
}

#[test]
fn a_denied_call_can_only_complete_without_running() {
    let (mut harness, approval) = pending();
    let decision = ApprovalDecision::Deny {
        reason: Some(hn_code_session::DenyReason::new("no").unwrap()),
    };
    let plan = respond(&mut harness, approval, &decision).unwrap();
    harness.commit(plan);
    let entry = harness.session.state().approval(approval).unwrap();
    assert_eq!(
        entry.state,
        ApprovalState::Resolved(ApprovalResolution::Denied)
    );
    let row = harness.rows.approvals.get(&approval).unwrap();
    assert_eq!(row.deny_reason.as_ref().unwrap().as_str(), "no");
    let running = harness.session.state().running().unwrap();
    let turn = running.turn_id();
    let call = *running
        .tools()
        .iter()
        .find(|(_, tool)| tool.parent.is_some())
        .unwrap()
        .0;
    assert_eq!(running.tools()[&call].phase, ToolPhase::Refused);
    let start = hn_code_session::ToolCallStarted {
        turn_id: turn,
        tool_call_id: call,
        attempt_id: hn_code_session::re_exports::AttemptId::from_bytes([1; 16]),
        deadline_ms: 1,
        deadline_class: event_records::ToolDeadline::Native,
        environment: None,
    };
    let id = hn_code_session::re_exports::EventId::from_bytes([1; 16]);
    let at = harness.session.summary().unwrap().last_activity_at;
    let result =
        harness
            .session
            .begin(at)
            .event(id, hn_code_session::re_exports::Actor::Master, start);
    assert_eq!(
        crate::fixtures::rule_of(result),
        hn_code_session::ValidationRule::InvalidToolCallState
    );
    harness.finish_tool(turn, call, ToolStatus::Denied);
}

#[test]
fn a_second_response_conflicts_with_the_existing_outcome() {
    let (mut harness, approval) = pending();
    let plan = respond(&mut harness, approval, &approve()).unwrap();
    harness.commit(plan);
    let deny = ApprovalDecision::Deny { reason: None };
    let error = respond(&mut harness, approval, &deny).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Conflict {
            entity: SessionEntity::Approval,
            field: "state",
            current: ConflictCurrent::Approval(ApprovalOutcome::Approved),
        }
    );
    let entry = harness.session.state().approval(approval).unwrap();
    assert!(matches!(
        entry.state,
        ApprovalState::Resolved(ApprovalResolution::Approved { .. })
    ));
}

#[test]
fn replaying_a_stored_resolution_through_the_projector_conflicts() {
    let (mut harness, approval) = pending();
    let plan = respond(&mut harness, approval, &approve()).unwrap();
    let event = crate::rows::typed(&plan.commit().events()[0].record);
    harness.commit(plan);
    let at = harness.session.summary().unwrap().last_activity_at;
    let result = harness.session.begin(at).event(
        hn_code_session::re_exports::EventId::from_bytes([1; 16]),
        hn_code_session::re_exports::Actor::Master,
        event,
    );
    assert!(matches!(
        result.unwrap_err().kind(),
        ErrorKind::Conflict { .. }
    ));
}

#[test]
fn responding_to_an_unknown_approval_is_not_found() {
    let (mut harness, _) = pending();
    let error = respond(&mut harness, ApprovalId::from_bytes([99; 16]), &approve()).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::NotFound {
            entity: SessionEntity::Approval
        }
    );
}

#[test]
fn remember_mints_the_rule_id_and_adds_the_rule_in_the_same_commit() {
    let (mut harness, approval) = pending();
    let spec = AllowRuleSpec {
        tool: AllowRuleTool::new("edit").unwrap(),
        effect: Effect::WriteWorkspace,
        matcher: AllowMatcher::Any,
        environment: None,
    };
    let decision = ApprovalDecision::Approve {
        remember: Some(spec),
    };
    let revision = harness.session.state().policy().revision();
    let plan = respond(&mut harness, approval, &decision).unwrap();
    assert_eq!(
        kinds(plan.commit()),
        [EventKind::APPROVAL_RESOLVED, EventKind::ALLOW_RULE_ADDED]
    );
    harness.commit(plan);
    let policy = harness.session.state().policy();
    assert_eq!(policy.revision(), revision + 1);
    let rule = policy.rules().next().unwrap();
    let row = harness.rows.approvals.get(&approval).unwrap();
    assert_eq!(
        row.resolution,
        Some(ApprovalResolution::Approved {
            remember_rule_id: Some(rule.id)
        })
    );
    assert_eq!(harness.rows.rules[&rule.id].added_by, device());
    assert_eq!(harness.rows.policy_revision, revision + 1);
}

#[test]
fn stop_resolves_a_pending_approval_in_its_own_commit() {
    let (mut harness, approval) = pending();
    let stop_item = harness.item_id();
    let by = harness.by();
    let plan = harness
        .session
        .stop(
            stop_item,
            StopScope::RunningTurn,
            by,
            None,
            &mut harness.ids,
        )
        .unwrap();
    assert_eq!(
        kinds(plan.commit()),
        [EventKind::STOP_REQUESTED, EventKind::APPROVAL_RESOLVED]
    );
    let commit = harness.commit(plan);
    assert_eq!(commit.stop_targets().len(), 1);
    assert_eq!(commit.summary().status, SessionStatus::Running);
    let entry = harness.session.state().approval(approval).unwrap();
    assert_eq!(
        entry.state,
        ApprovalState::Resolved(ApprovalResolution::CancelledByStop)
    );
    let row = harness.rows.approvals.get(&approval).unwrap();
    assert_eq!(row.resolved_by, Some(device()));

    let error = respond(&mut harness, approval, &approve()).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Conflict {
            entity: SessionEntity::Approval,
            field: "state",
            current: ConflictCurrent::Approval(ApprovalOutcome::CancelledByStop),
        }
    );
}

#[test]
fn stop_with_nothing_running_plans_only_its_record() {
    let mut harness = Harness::new();
    let stop_item = harness.item_id();
    let by = harness.by();
    let plan = harness
        .session
        .stop(
            stop_item,
            StopScope::RunningTurn,
            by,
            None,
            &mut harness.ids,
        )
        .unwrap();
    let commit = harness.commit(plan);
    assert_eq!(kinds(&commit), [EventKind::STOP_REQUESTED]);
    assert_eq!(commit.queue().len(), 1);
    assert!(commit.queue()[0].terminal_seq.is_some());
}

#[test]
fn stop_everything_lists_executing_targets_first_within_the_event_bound() {
    let mut harness = Harness::new();
    let (running_item, _) = harness.start_turn();
    let mut queued = Vec::new();
    for _ in 0..256 {
        queued.push(harness.enqueue(crate::fixtures::turn_payload()));
    }
    let stop_item = harness.item_id();
    let by = harness.by();
    let plan = harness
        .session
        .stop(stop_item, StopScope::Everything, by, None, &mut harness.ids)
        .unwrap();
    let commit = harness.commit(plan);
    assert_eq!(
        commit.stop_targets().len(),
        257,
        "the table keeps every target"
    );
    let hn_code_session::SessionEvent::StopRequested(event) =
        crate::rows::typed(&commit.events()[0].record)
    else {
        panic!("first event is the stop");
    };
    assert_eq!(event.targets.len(), 256);
    assert_eq!(event.targets.as_slice()[0].item_id, running_item);
    assert!(
        harness.session.queue().item(queued[0]).is_none(),
        "queued items are cancelled"
    );
}

#[test]
fn a_timeout_resolves_as_timed_out_by_the_master() {
    let (mut harness, approval) = pending();
    let at = harness.now();
    let plan = harness
        .session
        .time_out_approval(approval, at, &mut harness.ids)
        .unwrap();
    harness.commit(plan);
    let row = harness.rows.approvals.get(&approval).unwrap();
    assert_eq!(row.resolution, Some(ApprovalResolution::TimedOut));
    assert_eq!(
        row.resolved_by,
        Some(hn_code_session::re_exports::Actor::Master)
    );
}

#[test]
fn two_approvals_can_be_pending_and_the_oldest_is_reported() {
    let (mut harness, approval) = pending();
    let turn = harness.session.state().running().unwrap().turn_id();
    let round = 1;
    let second = harness.pending_approval(turn, round, 2);
    assert_eq!(harness.session.summary().unwrap().pending_approval_count, 2);
    assert_eq!(
        harness.session.summary().unwrap().pending_approval,
        Some(approval)
    );
    let plan = respond(&mut harness, approval, &approve()).unwrap();
    harness.commit(plan);
    assert_eq!(harness.session.summary().unwrap().pending_approval_count, 1);
    assert_eq!(
        harness.session.summary().unwrap().pending_approval,
        Some(second)
    );
}

#[test]
fn approval_digests_differ_by_decision_and_repeat_for_the_same_one() {
    let id = ApprovalId::from_bytes([1; 16]);
    let deny = ApprovalDecision::Deny { reason: None };
    assert_eq!(approval_digest(id, &deny), approval_digest(id, &deny));
    assert_ne!(approval_digest(id, &deny), approval_digest(id, &approve()));
    assert_ne!(
        approval_digest(ApprovalId::from_bytes([2; 16]), &deny),
        approval_digest(id, &deny)
    );
}

mod environments {
    use event_records::{BoundedText, EffectSet};
    use hn_code_session::{
        ToolCallStarted, ToolDecision, ValidationRule,
        re_exports::{AttemptId, EnvironmentIdentity, ToolCallId, TurnId},
    };

    use super::*;
    use crate::fixtures::{rule_of, tool_completed};

    const A: Option<EnvironmentIdentity> = Some(EnvironmentIdentity::from_bytes([1; 32]));
    const B: Option<EnvironmentIdentity> = Some(EnvironmentIdentity::from_bytes([2; 32]));

    fn process() -> EffectSet {
        EffectSet::default().with(event_records::Effect::RunProcess)
    }

    /// A command waiting for approval in environment `A`.
    fn waiting() -> (Harness, TurnId, ToolCallId, ApprovalId) {
        let mut harness = Harness::new();
        let (_, turn) = harness.start_turn();
        let round = harness.open_round(turn);
        harness.ensure_parent(turn, round);
        let mut request =
            harness.child_request(turn, round, 1, process(), ToolDecision::NeedsApproval);
        request.environment = A;
        harness.event(request);
        let call = ToolCallId::from_bytes([1; 16]);
        let approval = ApprovalId::from_bytes([1; 16]);
        let asked = |environment| hn_code_session::ApprovalRequested {
            approval_id: approval,
            turn_id: turn,
            tool_call_id: call,
            tool_name: BoundedText::new("edit").unwrap(),
            effects: process(),
            args_preview: BoundedText::new("{}").unwrap(),
            args: None,
            args_digest: integrity_base::BlobDigest::of(b"{}"),
            args_size: 2,
            environment,
            remember_scopes: event_records::BoundedVec::new(vec![event_records::ApprovalScope {
                effect: event_records::Effect::RunProcess,
                matcher: event_records::Matcher::Any,
                pattern: BoundedText::default(),
            }])
            .unwrap(),
            timeout_at: None,
            proposed_diff: None,
        };
        for other in [None, B] {
            assert_eq!(
                refused(&harness, asked(other)),
                ValidationRule::InvalidApprovalRequest
            );
        }
        harness.event(asked(A));
        (harness, turn, call, approval)
    }

    fn refused(
        harness: &Harness,
        event: impl Into<hn_code_session::SessionEvent>,
    ) -> ValidationRule {
        let at = harness.session.summary().unwrap().last_activity_at;
        rule_of(harness.session.begin(at).event(
            hn_code_session::re_exports::EventId::from_bytes([1; 16]),
            hn_code_session::re_exports::Actor::Master,
            event,
        ))
    }

    fn remembering(environment: Option<EnvironmentIdentity>) -> ApprovalDecision {
        ApprovalDecision::Approve {
            remember: Some(AllowRuleSpec {
                tool: AllowRuleTool::new("edit").unwrap(),
                effect: Effect::RunProcess,
                matcher: AllowMatcher::Any,
                environment,
            }),
        }
    }

    #[test]
    fn remember_is_refused_for_another_environment_than_the_approved_one() {
        let (mut harness, _, _, approval) = waiting();
        for other in [None, B] {
            let error = respond(&mut harness, approval, &remembering(other)).unwrap_err();
            assert_eq!(
                error.kind(),
                ErrorKind::Validation {
                    rule: ValidationRule::UnrememberedRule
                }
            );
        }
        let plan = respond(&mut harness, approval, &remembering(A)).unwrap();
        harness.commit(plan);
        let rule = harness.session.state().policy().rules().next().unwrap();
        assert_eq!(rule.environment, A);
    }

    #[test]
    fn started_and_completed_must_name_the_requested_environment() {
        let (mut harness, turn, call, approval) = waiting();
        let plan = respond(&mut harness, approval, &approve()).unwrap();
        harness.commit(plan);
        let start = |environment| ToolCallStarted {
            turn_id: turn,
            tool_call_id: call,
            attempt_id: AttemptId::from_bytes([1; 16]),
            deadline_ms: 1,
            deadline_class: event_records::ToolDeadline::Native,
            environment,
        };
        for other in [None, B] {
            let rule = refused(&harness, start(other));
            assert_eq!(rule, ValidationRule::InvalidToolCallState);
        }
        harness.event(start(A));
        let mut done = tool_completed(turn, call, ToolStatus::Ok);
        assert_eq!(
            refused(&harness, done.clone()),
            ValidationRule::InvalidToolCallState
        );
        done.environment = A;
        harness.event(done);
    }

    #[test]
    fn a_changed_environment_closes_a_command_that_never_started() {
        let (mut harness, turn, call, approval) = waiting();
        let plan = respond(&mut harness, approval, &approve()).unwrap();
        harness.commit(plan);
        let mut done = tool_completed(turn, call, ToolStatus::EnvironmentChanged);
        done.environment = A;
        harness.event(done);
        let digest = harness
            .session
            .state()
            .running()
            .unwrap()
            .tools()
            .values()
            .find(|tool| tool.parent.is_none())
            .unwrap()
            .digest
            .clone();
        assert_eq!((digest.environment_changed, digest.started), (1, 0));
        assert!(digest.counts_consistent(0));
    }

    #[test]
    fn only_a_command_has_an_environment() {
        let mut harness = Harness::new();
        let (_, turn) = harness.start_turn();
        let round = harness.open_round(turn);
        harness.ensure_parent(turn, round);
        let effects = crate::fixtures::write_effects();
        let mut request =
            harness.child_request(turn, round, 1, effects, ToolDecision::NeedsApproval);
        request.environment = A;
        assert_eq!(refused(&harness, request), ValidationRule::DecisionMismatch);
    }
}
