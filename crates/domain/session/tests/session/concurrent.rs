//! Concurrent child lifecycle, durable progress and recovery.

use event_records::{ApprovalOutcome, BoundedText, BoundedVec, RecoveryReason, ToolStatus};
use hn_code_session::{
    ApprovalDecision, ApprovalRequested, ApprovalResolution, ApprovalState, CompletionPath,
    ConflictCurrent, ErrorKind, RecoveryInput, SessionEvent, SessionState, ToolDecision, ToolPhase,
};
use id_base::{ApprovalId, ToolCallId, TurnId};
use work_queue::{AttemptState, InterruptReason};

use crate::fixtures::{Harness, read_effects, write_effects};

fn request_approval(harness: &mut Harness, turn: TurnId, id: u8) {
    harness.event(ApprovalRequested {
        approval_id: ApprovalId::from_bytes([id; 16]),
        turn_id: turn,
        tool_call_id: ToolCallId::from_bytes([id; 16]),
        tool_name: BoundedText::new("edit").unwrap(),
        effects: write_effects(),
        args_preview: BoundedText::new("{}").unwrap(),
        args: None,
        args_digest: integrity_base::BlobDigest::of(b"{}"),
        args_size: 2,
        environment: None,
        remember_scopes: BoundedVec::empty(),
        timeout_at: None,
        proposed_diff: None,
    });
}

fn advance(harness: &mut Harness, turn: TurnId, id: u8, phase: u8) {
    let call = ToolCallId::from_bytes([id; 16]);
    let approval = ApprovalId::from_bytes([id; 16]);
    match phase {
        0 => request_approval(harness, turn, id),
        1 => {
            let by = harness.by();
            let plan = harness
                .session
                .respond_approval(
                    approval,
                    &ApprovalDecision::Approve { remember: None },
                    by,
                    None,
                    &mut harness.ids,
                )
                .unwrap();
            harness.commit(plan);
        }
        2 => {
            harness.start_tool(turn, call, id);
        }
        3 => harness.finish_tool(turn, call, ToolStatus::Ok),
        _ => unreachable!(),
    }
}

/// Each of the 70 ways of interleaving two ordered four-fact child sequences.
#[test]
fn legal_child_interleavings_restore_identically() {
    for mask in 0u8..=u8::MAX {
        if mask.count_ones() != 4 {
            continue;
        }
        let mut harness = Harness::new();
        let (item, turn) = harness.start_turn();
        let round = harness.open_round(turn);
        let parent = harness.ensure_parent(turn, round);
        harness.request_tool(turn, round, 1, write_effects(), ToolDecision::NeedsApproval);
        harness.request_tool(turn, round, 2, write_effects(), ToolDecision::NeedsApproval);
        let mut phases = [0; 2];
        for bit in 0..8 {
            let index = usize::from((mask >> bit) & 1);
            advance(&mut harness, turn, index as u8 + 1, phases[index]);
            phases[index] += 1;
            let restored = SessionState::restore(&harness.rows.snapshot(&harness.session)).unwrap();
            assert_eq!(&restored, harness.session.state());
        }
        let running = harness.session.state().running().unwrap();
        assert_eq!(running.tools().len(), 1);
        let digest = &running.tools()[&parent].digest;
        assert_eq!(
            (digest.total, digest.started, digest.ok, digest.peak_open),
            (2, 2, 2, 2)
        );
        harness.finish_parent(turn);
        harness.complete(item, CompletionPath::Completed);
    }
}

#[test]
fn recovery_cuts_close_pending_approvals_and_children_before_parent() {
    for cut in 0..=8 {
        let mut harness = Harness::new();
        let (_, turn) = harness.start_turn();
        let round = harness.open_round(turn);
        harness.ensure_parent(turn, round);
        harness.request_tool(turn, round, 1, write_effects(), ToolDecision::NeedsApproval);
        harness.request_tool(turn, round, 2, write_effects(), ToolDecision::NeedsApproval);
        for step in 0..cut {
            advance(&mut harness, turn, step % 2 + 1, step / 2);
        }
        let input = RecoveryInput {
            reason: InterruptReason::Crash,
            recovery_reason: RecoveryReason::Crash,
            prior_fence: 0,
            attempts: harness
                .rows
                .attempts
                .values()
                .filter(|attempt| attempt.state == AttemptState::Started)
                .copied()
                .collect(),
            spools: Vec::new(),
            at: harness.now(),
        };
        let plan = harness.session.recover(&input, &mut harness.ids).unwrap();
        harness.commit(plan);
        assert!(harness.session.state().running().is_none());
        assert!(
            harness
                .rows
                .attempts
                .values()
                .all(|attempt| attempt.state == AttemptState::Finished)
        );
        assert!(
            harness
                .rows
                .approvals
                .values()
                .all(|approval| approval.resolution.is_some())
        );
    }
}

/// Every cut of every interleaving closes approvals, children by ordinal, parent, then turn.
#[test]
fn recovery_at_every_commit_boundary_closes_in_order() {
    for mask in (0u8..=u8::MAX).filter(|mask| mask.count_ones() == 4) {
        for cut in 0..=8 {
            let mut harness = Harness::new();
            let (_, turn) = harness.start_turn();
            let round = harness.open_round(turn);
            let parent = harness.ensure_parent(turn, round);
            harness.request_tool(turn, round, 1, write_effects(), ToolDecision::NeedsApproval);
            harness.request_tool(turn, round, 2, write_effects(), ToolDecision::NeedsApproval);
            let mut phases = [0; 2];
            for bit in 0..cut {
                let index = usize::from((mask >> bit) & 1);
                advance(&mut harness, turn, index as u8 + 1, phases[index]);
                phases[index] += 1;
            }
            let input = RecoveryInput {
                reason: InterruptReason::Crash,
                recovery_reason: RecoveryReason::Crash,
                prior_fence: 0,
                attempts: harness
                    .rows
                    .attempts
                    .values()
                    .filter(|attempt| attempt.state == AttemptState::Started)
                    .copied()
                    .collect(),
                spools: Vec::new(),
                at: harness.now(),
            };
            let pending: Vec<_> = harness
                .session
                .state()
                .running()
                .unwrap()
                .pending_approvals()
                .collect();
            let plan = harness.session.recover(&input, &mut harness.ids).unwrap();
            let commit = harness.commit(plan);
            let events: Vec<SessionEvent> = commit
                .events()
                .iter()
                .map(|event| event.record.record().decode_body().unwrap())
                .map(|body| SessionEvent::try_from(body).unwrap())
                .collect();
            let resolved: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    SessionEvent::ApprovalResolved(event) => Some(event.approval_id),
                    _ => None,
                })
                .collect();
            assert_eq!(resolved, pending, "mask {mask:#b} cut {cut}");
            let closed: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    SessionEvent::ToolCallCompleted(event) => Some(event.tool_call_id),
                    _ => None,
                })
                .collect();
            let mut expected: Vec<_> = (0..2)
                .filter(|index| phases[*index] < 4)
                .map(|index| ToolCallId::from_bytes([index as u8 + 1; 16]))
                .collect();
            expected.push(parent);
            assert_eq!(closed, expected, "mask {mask:#b} cut {cut}");
            let place = |found: fn(&SessionEvent) -> bool| events.iter().position(found);
            let last_approval = events
                .iter()
                .rposition(|event| matches!(event, SessionEvent::ApprovalResolved(_)));
            let first_call = place(|event| matches!(event, SessionEvent::ToolCallCompleted(_)));
            assert!(last_approval < first_call);
            let round = place(|event| matches!(event, SessionEvent::RoundAdmissionClosed(_)));
            let turn = place(|event| matches!(event, SessionEvent::TurnFinished(_)));
            assert!(first_call < round && round < turn);
            let restored = SessionState::restore(&harness.rows.snapshot(&harness.session)).unwrap();
            assert_eq!(&restored, harness.session.state());
        }
    }
}

#[test]
fn unresolved_cleanup_closes_the_open_child_and_parent_interrupted() {
    for unresolved in [false, true] {
        let mut harness = Harness::new();
        let (item, turn) = harness.start_turn();
        let round = harness.open_round(turn);
        harness.ensure_parent(turn, round);
        let call = harness.request_tool(turn, round, 1, read_effects(), ToolDecision::AutoAllowed);
        harness.start_tool(turn, call, 1);
        let completion = hn_code_session::Completion {
            item,
            path: CompletionPath::Failed {
                class: work_queue::FailureClass::Internal,
                message: None,
                detail: None,
            },
            stop: None,
            open_blocks: Vec::new(),
            spools: Vec::new(),
            active_ms: 0,
            wall_ms: 0,
            changes: None,
            cleanup_incomplete: unresolved,
            at: harness.now(),
        };
        let plan = harness
            .session
            .complete_turn(completion, &mut harness.ids)
            .unwrap();
        let commit = harness.commit(plan);
        let mut statuses = Vec::new();
        for event in commit.events() {
            let body = event.record.record().decode_body().unwrap();
            match SessionEvent::try_from(body).unwrap() {
                SessionEvent::ToolCallCompleted(event) => statuses.push(event.status),
                SessionEvent::TurnFinished(event) => {
                    assert_eq!(event.cleanup_incomplete, unresolved);
                }
                _ => {}
            }
        }
        let expected = if unresolved {
            ToolStatus::Interrupted
        } else {
            ToolStatus::Cancelled
        };
        assert_eq!(statuses, [expected; 2]);
    }
}

#[test]
fn a_rule_remembered_after_the_decision_keeps_the_stricter_request_legal() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let first = harness.pending_approval(turn, round, 1);
    let undecided =
        harness.child_request(turn, round, 2, write_effects(), ToolDecision::NeedsApproval);
    let by = harness.by();
    let remember = work_queue::AllowRuleSpec {
        tool: work_queue::AllowRuleTool::new("edit").unwrap(),
        effect: work_queue::Effect::WriteWorkspace,
        matcher: work_queue::AllowMatcher::Any,
        environment: None,
    };
    let plan = harness
        .session
        .respond_approval(
            first,
            &ApprovalDecision::Approve {
                remember: Some(remember),
            },
            by,
            None,
            &mut harness.ids,
        )
        .unwrap();
    harness.commit(plan);
    harness.event(undecided);
    request_approval(&mut harness, turn, 2);
}

#[test]
fn denial_interrupts_pending_siblings_and_prevents_late_start() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let parent = harness.ensure_parent(turn, round);
    let read = harness.request_tool(turn, round, 3, read_effects(), ToolDecision::AutoAllowed);
    harness.start_tool(turn, read, 3);
    let first = harness.pending_approval(turn, round, 1);
    let second = harness.pending_approval(turn, round, 2);
    let by = harness.by();
    let plan = harness
        .session
        .respond_approval(
            first,
            &ApprovalDecision::Deny { reason: None },
            by,
            None,
            &mut harness.ids,
        )
        .unwrap();
    harness.commit(plan);
    let state = harness.session.state();
    assert_eq!(
        state.approval(second).unwrap().state,
        ApprovalState::Resolved(ApprovalResolution::Interrupted)
    );
    let running = state.running().unwrap();
    assert!(running.tools()[&parent].aborted);
    assert_eq!(running.tools()[&read].phase, ToolPhase::Running);
    let by = harness.by();
    let late = harness
        .session
        .respond_approval(
            second,
            &ApprovalDecision::Approve { remember: None },
            by,
            None,
            &mut harness.ids,
        )
        .unwrap_err();
    assert!(matches!(
        late.kind(),
        ErrorKind::Conflict {
            current: ConflictCurrent::Approval(ApprovalOutcome::Interrupted),
            ..
        }
    ));
    let request = harness.child_request(turn, round, 4, read_effects(), ToolDecision::AutoAllowed);
    assert!(
        harness
            .build(|builder, ids| {
                builder.event(
                    hn_code_session::IdSource::event_id(ids)?,
                    work_queue::Actor::Master,
                    request,
                )?;
                Ok(())
            })
            .is_err()
    );
    harness.finish_tool(turn, read, ToolStatus::Cancelled);
    harness.finish_tool(turn, ToolCallId::from_bytes([1; 16]), ToolStatus::Denied);
    harness.finish_tool(turn, ToolCallId::from_bytes([2; 16]), ToolStatus::Cancelled);
    harness.finish_parent(turn);
}

#[test]
fn completed_world_changes_are_retained_in_failed_turn_evidence() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let approval = harness.pending_approval(turn, round, 1);
    let by = harness.by();
    let plan = harness
        .session
        .respond_approval(
            approval,
            &ApprovalDecision::Approve { remember: None },
            by,
            None,
            &mut harness.ids,
        )
        .unwrap();
    harness.commit(plan);
    let call = ToolCallId::from_bytes([1; 16]);
    harness.start_tool(turn, call, 1);
    harness.finish_tool(turn, call, ToolStatus::Ok);
    harness.finish_parent(turn);
    assert!(
        harness
            .rows
            .attempts
            .values()
            .all(|attempt| attempt.state == AttemptState::Finished)
    );
    harness.complete(
        item,
        CompletionPath::Failed {
            class: work_queue::FailureClass::Internal,
            message: None,
            detail: None,
        },
    );
    assert_eq!(
        harness.rows.turns[&turn].ending_effects,
        Some(work_queue::Effects::Possible)
    );
}

#[test]
fn completed_tool_and_approval_ids_cannot_be_reused_in_next_turn() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let first = harness.pending_approval(turn, round, 1);
    let by = harness.by();
    let plan = harness
        .session
        .respond_approval(
            first,
            &ApprovalDecision::Deny { reason: None },
            by,
            None,
            &mut harness.ids,
        )
        .unwrap();
    harness.commit(plan);
    harness.finish_tool(turn, ToolCallId::from_bytes([1; 16]), ToolStatus::Denied);
    harness.finish_parent(turn);
    harness.complete(item, CompletionPath::Completed);
    assert!(harness.session.state().approval(first).is_none());
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    harness.ensure_parent(turn, round);
    let request =
        harness.child_request(turn, round, 1, write_effects(), ToolDecision::NeedsApproval);
    let err = harness
        .build(|builder, ids| {
            builder.event(
                hn_code_session::IdSource::event_id(ids)?,
                work_queue::Actor::Master,
                request,
            )?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(
        err.kind(),
        ErrorKind::Validation {
            rule: hn_code_session::ValidationRule::DuplicateToolCall
        }
    );
    let second = harness.request_tool(turn, round, 2, write_effects(), ToolDecision::NeedsApproval);
    let approval = ApprovalRequested {
        approval_id: first,
        turn_id: turn,
        tool_call_id: second,
        tool_name: BoundedText::new("edit").unwrap(),
        effects: write_effects(),
        args_preview: BoundedText::new("{}").unwrap(),
        args: None,
        args_digest: integrity_base::BlobDigest::of(b"{}"),
        args_size: 2,
        environment: None,
        remember_scopes: BoundedVec::empty(),
        timeout_at: None,
        proposed_diff: None,
    };
    let err = harness
        .build(|builder, ids| {
            builder.event(
                hn_code_session::IdSource::event_id(ids)?,
                work_queue::Actor::Master,
                approval,
            )?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(
        err.kind(),
        ErrorKind::Validation {
            rule: hn_code_session::ValidationRule::DuplicateApproval
        }
    );
}

#[test]
fn parent_completion_and_new_round_refuse_open_children() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let parent = harness.ensure_parent(turn, round);
    let child = harness.request_tool(turn, round, 1, read_effects(), ToolDecision::AutoAllowed);
    let mut completed = crate::fixtures::tool_completed(turn, parent, ToolStatus::Ok);
    completed.child_digest = Some(event_records::ChildDigest::default());
    let err = harness
        .build(|builder, ids| {
            builder.event(
                hn_code_session::IdSource::event_id(ids)?,
                work_queue::Actor::Master,
                completed,
            )?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(
        err.kind(),
        ErrorKind::Validation {
            rule: hn_code_session::ValidationRule::InvalidToolCallState
        }
    );
    let err = harness
        .build(|builder, ids| {
            builder.event(
                hn_code_session::IdSource::event_id(ids)?,
                work_queue::Actor::Master,
                hn_code_session::ModelCallStarted {
                    turn_id: turn,
                    round: round + 1,
                    profile_id: crate::fixtures::profile(),
                    model: BoundedText::new("test").unwrap(),
                    context_root_id: None,
                    context_bytes: 0,
                    context_turns: 0,
                },
            )?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(
        err.kind(),
        ErrorKind::Validation {
            rule: hn_code_session::ValidationRule::InvalidRound
        }
    );
    harness.finish_tool(turn, child, ToolStatus::Cancelled);
    harness.finish_parent(turn);
}

#[test]
fn denial_cuts_off_remaining_model_intents() {
    use crate::fixtures::{tool_completed, tool_request};
    use event_records::{FinishReason, RoundAdmission, RoundCutoff, ToolOrigin};
    use hn_code_session::RoundAdmissionClosed;

    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    harness.close_round_with_intents(turn, round, FinishReason::ToolUse, 2);
    let parent = harness.ensure_parent(turn, round);
    let approval = harness.pending_approval(turn, round, 1);
    let by = harness.by();
    let plan = harness
        .session
        .respond_approval(
            approval,
            &ApprovalDecision::Deny { reason: None },
            by,
            None,
            &mut harness.ids,
        )
        .unwrap();
    harness.commit(plan);
    harness.finish_tool(turn, ToolCallId::from_bytes([1; 16]), ToolStatus::Denied);
    let mut end = tool_completed(turn, parent, ToolStatus::Error);
    end.child_digest = Some(
        harness.session.state().running().unwrap().tools()[&parent]
            .digest
            .clone(),
    );
    harness.event(end);
    assert!(
        harness
            .session
            .state()
            .running()
            .unwrap()
            .permission_cutoff()
    );
    let mut request = tool_request(
        turn,
        round,
        2,
        event_records::EffectSet::default().with(event_records::Effect::Delegates),
        ToolDecision::Delegated,
    );
    request.tool_name = BoundedText::new("run_script").unwrap();
    request.origin = ToolOrigin::Model {
        ordinal: 1,
        provider_call_id: BoundedText::new("second").unwrap(),
    };
    assert!(
        harness
            .build(|builder, ids| {
                builder.event(
                    hn_code_session::IdSource::event_id(ids)?,
                    work_queue::Actor::Master,
                    request,
                )?;
                Ok(())
            })
            .is_err()
    );
    let wrong = RoundAdmissionClosed {
        turn_id: turn,
        round,
        admission: RoundAdmission {
            admitted: 1,
            cutoff: Some(RoundCutoff::Failure),
        },
    };
    assert!(
        harness
            .build(|builder, ids| {
                builder.event(
                    hn_code_session::IdSource::event_id(ids)?,
                    work_queue::Actor::Master,
                    wrong,
                )?;
                Ok(())
            })
            .is_err()
    );
    harness.event(RoundAdmissionClosed {
        turn_id: turn,
        round,
        admission: RoundAdmission {
            admitted: 1,
            cutoff: Some(RoundCutoff::PermissionDenied),
        },
    });
    let _next = harness.open_round(turn);
}
