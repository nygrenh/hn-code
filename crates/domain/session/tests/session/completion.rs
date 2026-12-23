//! Completion atomicity: the terminal item state and its end event share one commit.

use event_records::{
    BoundedText, Content, EventKind, FinishReason, ModelCallStatus, RecoveryReason, ToolStatus,
    Usage,
};
use hn_code_session::{
    BlockState, Completion, CompletionPath, ErrorReason, OpenBlockEnd, RecoveryInput,
    SessionCommit, SessionEvent, SessionStatus, StopOrigin, ToolCallState, ToolDecision, TurnClaim,
    TurnEnd, TurnFinished, TurnState, ValidationRule as Rule, WorkspaceActionEnd,
    WorkspaceActionFinished, WorkspaceEnd,
    re_exports::{
        Actor, ApprovalId, AttemptId, Attribution, BlobDigest, Effects, FailureClass,
        FailureMessage, InterruptReason, ItemId, PicoUsd, StopScope, TurnId,
    },
};
use work_queue::{
    Argv, AttemptState, Delivery, EnqueueCommand, ExecuteCommand, ExecuteTimeout, FinishOutcome,
    ItemPayload, Lane, StateKind, TurnOverrides, WorkingDir,
};

use crate::{
    fixtures::{Harness, device, message, read_effects, rule_of, turn_payload},
    rows::{kinds, typed},
};

/// Asserts the invariant: the end event and terminal row are in this commit, anchored.
fn assert_atomic(commit: &SessionCommit, item: ItemId, state: StateKind, end_kind: EventKind) {
    let end = commit
        .events()
        .iter()
        .find(|event| event.record.record().kind() == end_kind)
        .expect("end event in the commit");
    let write = commit
        .queue()
        .iter()
        .find(|write| {
            write.mutation.item().id() == item && write.mutation.item().state().is_terminal()
        })
        .expect("terminal row in the commit");
    assert_eq!(write.mutation.item().state().kind(), state);
    assert_eq!(write.terminal_seq, Some(end.record.record().seq()));
}

fn turn_end(commit: &SessionCommit) -> TurnFinished {
    commit
        .events()
        .iter()
        .find_map(|event| match typed(&event.record) {
            SessionEvent::TurnFinished(finished) => Some(*finished),
            _ => None,
        })
        .expect("TurnFinished")
}

fn stop(harness: &mut Harness) -> StopOrigin {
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
    harness.commit(plan);
    StopOrigin {
        stop_item,
        by: by.by,
    }
}

#[test]
fn succeeded_path_is_atomic_and_totals_come_from_the_projection() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    harness.close_round(turn, round, FinishReason::EndTurn);
    let commit = harness.complete(item, CompletionPath::Completed);
    assert_atomic(
        &commit,
        item,
        StateKind::Succeeded,
        EventKind::TURN_FINISHED,
    );
    let finished = turn_end(&commit);
    assert_eq!(finished.rounds, 1);
    assert_eq!(finished.usage.input, 3);
    assert_eq!(commit.summary().status, SessionStatus::Idle);
    assert_eq!(harness.rows.turns[&turn].state, TurnState::Completed);
}

fn close_costed_round(
    harness: &mut Harness,
    turn: TurnId,
    cost: Option<u64>,
    upstream: Option<u64>,
) {
    let round = harness.open_round(turn);
    harness.event(hn_code_session::ModelCallCompleted {
        turn_id: turn,
        round,
        status: ModelCallStatus::Ok,
        finish_reason: Some(FinishReason::EndTurn),
        intent_count: 0,
        error_class: None,
        usage: Usage {
            input: u64::MAX,
            cost: cost.map(PicoUsd::from_pico),
            upstream_cost: upstream.map(PicoUsd::from_pico),
            ..Usage::default()
        },
        latency_ms: 1,
        first_event_ms: None,
        served_model: None,
        served_provider: None,
        replay: None,
    });
}

#[test]
fn turn_cost_sums_reported_rounds_and_saturates() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    close_costed_round(&mut harness, turn, None, None);
    assert_eq!(harness.rows.turns[&turn].usage.cost, None);
    close_costed_round(&mut harness, turn, Some(1_500), None);
    close_costed_round(&mut harness, turn, None, Some(7));
    close_costed_round(&mut harness, turn, Some(500), Some(u64::MAX));
    let commit = harness.complete(item, CompletionPath::Completed);
    let usage = turn_end(&commit).usage;
    assert_eq!(usage.cost, Some(PicoUsd::from_pico(2_000)));
    assert_eq!(usage.upstream_cost, Some(PicoUsd::MAX));
    assert_eq!(usage.input, u64::MAX, "token counters saturate too");
    assert_eq!(harness.rows.turns[&turn].usage, usage);
}

#[test]
fn turn_cost_stays_unreported_without_a_reported_round() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    close_costed_round(&mut harness, turn, None, None);
    close_costed_round(&mut harness, turn, None, None);
    let commit = harness.complete(item, CompletionPath::Completed);
    let usage = turn_end(&commit).usage;
    assert_eq!((usage.cost, usage.upstream_cost), (None, None));
}

#[test]
fn failed_path_is_atomic_and_sets_the_error_status() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    let commit = harness.complete(
        item,
        CompletionPath::Failed {
            class: FailureClass::ProviderAuth,
            message: Some(FailureMessage::truncated("no key")),
            detail: None,
        },
    );
    assert_atomic(&commit, item, StateKind::Failed, EventKind::TURN_FINISHED);
    assert_eq!(
        commit.summary().status,
        SessionStatus::Error(ErrorReason::Failed)
    );
    assert_eq!(
        harness.rows.turns[&turn].failure_class,
        Some(FailureClass::ProviderAuth)
    );
    let TurnEnd::Failed { message, .. } = turn_end(&commit).end else {
        panic!("failed");
    };
    assert_eq!(message.unwrap().as_str(), "no key");
}

#[test]
fn stopped_path_closes_everything_and_records_stop_applied() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let kept = harness.open_block(turn, round, 1);
    let dropped = harness.open_block(turn, round, 2);
    let call = harness.request_tool(turn, round, 1, read_effects(), ToolDecision::AutoAllowed);
    let attempt = harness.start_tool(turn, call, 1);
    let origin = stop(&mut harness);
    let completion = Completion {
        item,
        path: CompletionPath::Stopped {
            drain_timeout: false,
        },
        stop: Some(origin),
        open_blocks: vec![OpenBlockEnd {
            block: kept,
            content: Content::Inline(BoundedText::new("partial").unwrap()),
        }],
        spools: Vec::new(),
        active_ms: 1,
        wall_ms: 2,
        changes: None,
        cleanup_incomplete: false,
        at: harness.now(),
    };
    let plan = harness
        .session
        .complete_turn(completion, &mut harness.ids)
        .unwrap();
    let commit = harness.commit(plan);
    assert_atomic(&commit, item, StateKind::Stopped, EventKind::TURN_FINISHED);
    assert_eq!(
        kinds(&commit),
        [
            EventKind::BLOCK_COMPLETED,
            EventKind::BLOCK_ABORTED,
            EventKind::TOOL_CALL_COMPLETED,
            EventKind::TOOL_CALL_COMPLETED,
            EventKind::ROUND_ADMISSION_CLOSED,
            EventKind::TURN_FINISHED,
            EventKind::STOP_APPLIED,
        ]
    );
    let finished = turn_end(&commit);
    assert_eq!(
        finished.end,
        TurnEnd::Stopped {
            effects: work_queue::Effects::None,
            stop_item_id: Some(origin.stop_item)
        }
    );
    assert!(!finished.cleanup_incomplete);
    assert!(harness.rows.blocks[&kept].partial);
    assert_eq!(harness.rows.blocks[&dropped].state, BlockState::Aborted);
    assert_eq!(
        harness.rows.tool_calls[&call].state,
        ToolCallState::Completed
    );
    assert_eq!(
        harness.rows.tool_calls[&call].status,
        Some(ToolStatus::Cancelled)
    );
    assert_eq!(
        harness.rows.attempts[&attempt].state,
        AttemptState::Finished
    );
    assert_eq!(
        commit.events()[5].record.record().actor(),
        event_records::Actor::Device(match device() {
            Actor::Device(id) => id,
            Actor::Master => unreachable!(),
        }),
        "the stopper is attributed"
    );
}

#[test]
fn drain_timeout_path_records_incomplete_cleanup() {
    let mut harness = Harness::new();
    let (item, _) = harness.start_turn();
    let origin = stop(&mut harness);
    let completion = Completion {
        item,
        path: CompletionPath::Stopped {
            drain_timeout: true,
        },
        stop: Some(origin),
        open_blocks: Vec::new(),
        spools: Vec::new(),
        active_ms: 1,
        wall_ms: 2,
        changes: None,
        cleanup_incomplete: false,
        at: harness.now(),
    };
    let plan = harness
        .session
        .complete_turn(completion, &mut harness.ids)
        .unwrap();
    let commit = harness.commit(plan);
    assert_atomic(&commit, item, StateKind::Stopped, EventKind::TURN_FINISHED);
    assert!(turn_end(&commit).cleanup_incomplete);
    let applied = commit
        .events()
        .iter()
        .find_map(|event| match typed(&event.record) {
            SessionEvent::StopApplied(applied) => Some(*applied),
            _ => None,
        })
        .unwrap();
    assert_eq!(applied.result, event_records::StopResult::DrainTimeout);
    assert!(applied.cleanup_incomplete);
}

#[test]
fn natural_completion_racing_a_stop_keeps_the_real_outcome() {
    let mut harness = Harness::new();
    let (item, _) = harness.start_turn();
    let origin = stop(&mut harness);
    let completion = Completion {
        item,
        path: CompletionPath::Completed,
        stop: Some(origin),
        open_blocks: Vec::new(),
        spools: Vec::new(),
        active_ms: 1,
        wall_ms: 2,
        changes: None,
        cleanup_incomplete: false,
        at: harness.now(),
    };
    let plan = harness
        .session
        .complete_turn(completion, &mut harness.ids)
        .unwrap();
    let commit = harness.commit(plan);
    assert_atomic(
        &commit,
        item,
        StateKind::Succeeded,
        EventKind::TURN_FINISHED,
    );
    assert_eq!(turn_end(&commit).end, TurnEnd::Completed);
    assert!(kinds(&commit).contains(&EventKind::STOP_APPLIED));
}

#[test]
fn a_stopping_item_cannot_complete_without_its_stop() {
    let mut harness = Harness::new();
    let (item, _) = harness.start_turn();
    stop(&mut harness);
    let completion = Completion {
        item,
        path: CompletionPath::Completed,
        stop: None,
        open_blocks: Vec::new(),
        spools: Vec::new(),
        active_ms: 1,
        wall_ms: 2,
        changes: None,
        cleanup_incomplete: false,
        at: harness.now(),
    };
    assert!(
        harness
            .session
            .complete_turn(completion, &mut harness.ids)
            .is_err()
    );
}

#[test]
fn a_stopped_path_needs_a_stopping_item() {
    let mut harness = Harness::new();
    let (item, _) = harness.start_turn();
    let origin = StopOrigin {
        stop_item: ItemId::from_bytes([9; 16]),
        by: Actor::Master,
    };
    let completion = Completion {
        item,
        path: CompletionPath::Stopped {
            drain_timeout: false,
        },
        stop: Some(origin),
        open_blocks: Vec::new(),
        spools: Vec::new(),
        active_ms: 1,
        wall_ms: 2,
        changes: None,
        cleanup_incomplete: false,
        at: harness.now(),
    };
    assert!(
        harness
            .session
            .complete_turn(completion, &mut harness.ids)
            .is_err()
    );
}

#[test]
fn interrupted_path_with_a_running_read_reports_no_effects() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let block = harness.open_block(turn, round, 1);
    let call = harness.request_tool(turn, round, 1, read_effects(), ToolDecision::AutoAllowed);
    let attempt = harness.start_tool(turn, call, 1);
    let attempts = harness.rows.attempts.values().copied().collect();
    let output = event_records::BlobRef {
        digest: BlobDigest::of(b"spool"),
        size: 5,
        media_type: event_records::MediaType::new("text/plain").unwrap(),
    };
    let input = RecoveryInput {
        reason: InterruptReason::Crash,
        recovery_reason: RecoveryReason::Crash,
        prior_fence: 4,
        attempts,
        spools: vec![hn_code_session::SpooledOutput {
            owner: hn_code_session::SpoolOwner::ToolCall(call),
            output: output.clone(),
            preview: BoundedText::new("spo").unwrap(),
        }],
        at: harness.now(),
    };
    let plan = harness.session.recover(&input, &mut harness.ids).unwrap();
    let commit = harness.commit(plan);
    assert_eq!(kinds(&commit)[0], EventKind::RECOVERED);
    assert_atomic(
        &commit,
        item,
        StateKind::Interrupted,
        EventKind::TURN_FINISHED,
    );
    assert_eq!(
        turn_end(&commit).end,
        TurnEnd::Interrupted {
            effects: Effects::None,
            reason: InterruptReason::Crash,
        }
    );
    assert_eq!(
        commit.summary().status,
        SessionStatus::Error(ErrorReason::Interrupted)
    );
    assert_eq!(harness.rows.blocks[&block].state, BlockState::Aborted);
    assert_eq!(
        harness.rows.tool_calls[&call].status,
        Some(ToolStatus::Interrupted)
    );
    assert_eq!(
        harness.rows.attempts[&attempt].state,
        AttemptState::Finished
    );
    assert!(
        commit
            .blobs()
            .iter()
            .any(|blob| blob.digest == output.digest)
    );
    let completed = commit
        .events()
        .iter()
        .find_map(|event| match typed(&event.record) {
            SessionEvent::ToolCallCompleted(event) => Some(*event),
            _ => None,
        })
        .expect("ToolCallCompleted");
    assert_eq!(completed.partial_effects, Effects::None);
    assert_eq!(completed.output, Some(output.clone()));
    let finishes = commit
        .attempts()
        .iter()
        .filter(|change| matches!(change, hn_code_session::AttemptChange::Finished { .. }))
        .count();
    assert_eq!(finishes, 2, "both attempts close once");
}

#[test]
fn interrupted_path_before_any_effect_reports_no_effects_and_keeps_the_queue() {
    let mut harness = Harness::new();
    let (item, _) = harness.start_turn();
    let queued = harness.enqueue(turn_payload());
    let input = RecoveryInput {
        reason: InterruptReason::Shutdown,
        recovery_reason: RecoveryReason::UncleanShutdown,
        prior_fence: 0,
        attempts: Vec::new(),
        spools: Vec::new(),
        at: harness.now(),
    };
    let plan = harness.session.recover(&input, &mut harness.ids).unwrap();
    let commit = harness.commit(plan);
    assert_atomic(
        &commit,
        item,
        StateKind::Interrupted,
        EventKind::TURN_FINISHED,
    );
    assert_eq!(
        turn_end(&commit).end,
        TurnEnd::Interrupted {
            effects: Effects::None,
            reason: InterruptReason::Shutdown,
        }
    );
    assert!(
        harness.session.queue().item(queued).is_some(),
        "nothing is re-run or dropped"
    );
    assert_eq!(commit.summary().status, SessionStatus::Queued);
}

#[test]
fn recovery_resolves_a_pending_approval_as_interrupted() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let approval: ApprovalId = harness.pending_approval(turn, round, 1);
    let input = RecoveryInput {
        reason: InterruptReason::Crash,
        recovery_reason: RecoveryReason::Crash,
        prior_fence: 0,
        attempts: Vec::new(),
        spools: Vec::new(),
        at: harness.now(),
    };
    let plan = harness.session.recover(&input, &mut harness.ids).unwrap();
    harness.commit(plan);
    assert_eq!(
        harness.rows.approvals[&approval].resolution,
        Some(hn_code_session::ApprovalResolution::Interrupted)
    );
}

#[test]
fn only_a_spent_budget_cancels_a_pending_approval_as_a_stop_does() {
    use hn_code_session::ApprovalResolution as Resolution;
    for (class, resolution) in [
        (
            FailureClass::TurnBudgetExceeded,
            Resolution::CancelledByStop,
        ),
        (FailureClass::Internal, Resolution::Interrupted),
    ] {
        let mut harness = Harness::new();
        let (item, turn) = harness.start_turn();
        let round = harness.open_round(turn);
        let approval: ApprovalId = harness.pending_approval(turn, round, 1);
        let path = CompletionPath::Failed {
            class,
            message: None,
            detail: None,
        };
        harness.complete(item, path);
        assert_eq!(
            harness.rows.approvals[&approval].resolution,
            Some(resolution)
        );
    }
}

#[test]
fn pre_effect_failure_at_claim_is_one_commit_with_a_visible_turn() {
    let mut harness = Harness::new();
    let item = harness.enqueue(turn_payload());
    let claim = TurnClaim {
        item,
        model: None,
        message: message(),
        at: harness.now(),
    };
    let plan = harness.session.claim_turn(claim, &mut harness.ids).unwrap();
    let commit = harness.commit(plan);
    assert_eq!(
        kinds(&commit),
        [
            EventKind::TURN_STARTED,
            EventKind::USER_MESSAGE,
            EventKind::TURN_FINISHED
        ]
    );
    assert_atomic(&commit, item, StateKind::Failed, EventKind::TURN_FINISHED);
    let claimed = commit
        .queue()
        .iter()
        .find(|write| write.mutation.change() == work_queue::QueueChangeKind::Claimed)
        .unwrap();
    assert_eq!(
        claimed.claim_seq,
        Some(commit.events()[0].record.record().seq())
    );
    assert!(matches!(
        turn_end(&commit).end,
        TurnEnd::Failed {
            effects: work_queue::Effects::None,
            class: FailureClass::NoProfile,
            ..
        }
    ));
    assert!(harness.session.state().running().is_none());
    assert_eq!(
        commit.summary().status,
        SessionStatus::Error(ErrorReason::Failed)
    );
}

#[test]
fn turn_finished_without_the_item_change_is_refused() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let plan = harness.build(|builder, ids| {
        let id = hn_code_session::IdSource::event_id(ids)?;
        builder.event(
            id,
            Actor::Master,
            TurnFinished {
                turn_id: turn,
                end: TurnEnd::Completed,
                cleanup_incomplete: false,
                rounds: 0,
                usage: Usage::default(),
                active_ms: 0,
                wall_ms: 0,
                changes: None,
            },
        )?;
        Ok(())
    });
    assert_eq!(rule_of(plan), Rule::CompletionMismatch);
}

#[test]
fn the_item_change_without_turn_finished_is_refused() {
    let mut harness = Harness::new();
    let (item, _) = harness.start_turn();
    let by = harness.by();
    let mutations = harness
        .session
        .queue()
        .finish(item, FinishOutcome::Succeeded, by)
        .unwrap();
    let plan = harness.build(|builder, _| {
        builder.queue_all(mutations);
        Ok(())
    });
    assert_eq!(rule_of(plan), Rule::CompletionMismatch);
}

#[test]
fn a_turn_outcome_that_disagrees_with_the_item_state_is_refused() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    let by = harness.by();
    let mutations = harness
        .session
        .queue()
        .finish(item, FinishOutcome::Succeeded, by)
        .unwrap();
    let plan = harness.build(|builder, ids| {
        let id = hn_code_session::IdSource::event_id(ids)?;
        builder.event(
            id,
            Actor::Master,
            TurnFinished {
                turn_id: turn,
                end: TurnEnd::Failed {
                    effects: work_queue::Effects::None,
                    class: FailureClass::Internal,
                    message: None,
                    detail: None,
                },
                cleanup_incomplete: false,
                rounds: 0,
                usage: Usage::default(),
                active_ms: 0,
                wall_ms: 0,
                changes: None,
            },
        )?;
        builder.queue_all(mutations);
        Ok(())
    });
    assert_eq!(rule_of(plan), Rule::CompletionMismatch);
}

fn workspace_item(harness: &mut Harness) -> ItemId {
    let item = harness.item_id();
    let by = harness.by();
    let payload = ItemPayload::Workspace(ExecuteCommand {
        argv: Argv::new(vec!["make".to_owned()]).unwrap(),
        cwd: WorkingDir::new("").unwrap(),
        timeout: ExecuteTimeout::from_millis(1000).unwrap(),
    });
    let command = EnqueueCommand::new(
        Lane::Workspace,
        payload,
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .unwrap();
    let mutation = harness.session.queue().enqueue(item, &command, by).unwrap();
    let plan = harness
        .build(|builder, _| {
            builder.queue(mutation);
            Ok(())
        })
        .unwrap();
    harness.commit(plan);
    let at = harness.now();
    let plan = harness
        .session
        .claim_workspace_action(
            item,
            AttemptId::from_bytes([7; 16]),
            BoundedText::new("make").unwrap(),
            at,
            &mut harness.ids,
        )
        .unwrap();
    let commit = harness.commit(plan);
    assert_eq!(kinds(&commit), [EventKind::WORKSPACE_ACTION_STARTED]);
    assert_eq!(
        commit.queue()[0].claim_seq,
        Some(commit.events()[0].record.record().seq())
    );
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

#[test]
fn workspace_success_is_atomic_and_closes_its_attempt() {
    let mut harness = Harness::new();
    let item = workspace_item(&mut harness);
    let end = WorkspaceEnd {
        event: action_end(item, WorkspaceActionEnd::Succeeded),
        stop: None,
    };
    let at = harness.now();
    let plan = harness
        .session
        .finish_workspace_action(end, at, &mut harness.ids)
        .unwrap();
    let commit = harness.commit(plan);
    assert_atomic(
        &commit,
        item,
        StateKind::Succeeded,
        EventKind::WORKSPACE_ACTION_FINISHED,
    );
    assert!(matches!(
        commit.attempts(),
        [hn_code_session::AttemptChange::Finished { .. }]
    ));
}

#[test]
fn workspace_failure_is_atomic_and_sets_the_error_status() {
    let mut harness = Harness::new();
    let item = workspace_item(&mut harness);
    let end = WorkspaceEnd {
        event: action_end(
            item,
            WorkspaceActionEnd::Failed {
                class: FailureClass::WorkspaceError,
            },
        ),
        stop: None,
    };
    let at = harness.now();
    let plan = harness
        .session
        .finish_workspace_action(end, at, &mut harness.ids)
        .unwrap();
    let commit = harness.commit(plan);
    assert_atomic(
        &commit,
        item,
        StateKind::Failed,
        EventKind::WORKSPACE_ACTION_FINISHED,
    );
    assert_eq!(
        commit.summary().status,
        SessionStatus::Error(ErrorReason::Failed)
    );
}

#[test]
fn workspace_stop_is_atomic_with_stop_applied() {
    let mut harness = Harness::new();
    let item = workspace_item(&mut harness);
    let stop_item = harness.item_id();
    let by: Attribution = harness.by();
    let plan = harness
        .session
        .stop(stop_item, StopScope::Item(item), by, None, &mut harness.ids)
        .unwrap();
    harness.commit(plan);
    let end = WorkspaceEnd {
        event: action_end(item, WorkspaceActionEnd::Stopped),
        stop: Some(StopOrigin {
            stop_item,
            by: by.by,
        }),
    };
    let at = harness.now();
    let plan = harness
        .session
        .finish_workspace_action(end, at, &mut harness.ids)
        .unwrap();
    let commit = harness.commit(plan);
    assert_atomic(
        &commit,
        item,
        StateKind::Stopped,
        EventKind::WORKSPACE_ACTION_FINISHED,
    );
    assert!(kinds(&commit).contains(&EventKind::STOP_APPLIED));
}

#[test]
fn workspace_interruption_comes_only_from_recovery_with_its_spool_attached() {
    let mut harness = Harness::new();
    let item = workspace_item(&mut harness);
    let end = WorkspaceEnd {
        event: action_end(
            item,
            WorkspaceActionEnd::Interrupted {
                effects: Effects::Possible,
            },
        ),
        stop: None,
    };
    let at = harness.now();
    assert!(
        harness
            .session
            .finish_workspace_action(end, at, &mut harness.ids)
            .is_err()
    );

    let output = event_records::BlobRef {
        digest: BlobDigest::of(b"workspace spool"),
        size: 15,
        media_type: event_records::MediaType::new("text/plain").unwrap(),
    };
    let input = RecoveryInput {
        reason: InterruptReason::Crash,
        recovery_reason: RecoveryReason::Crash,
        prior_fence: 0,
        attempts: harness.rows.attempts.values().copied().collect(),
        spools: vec![hn_code_session::SpooledOutput {
            owner: hn_code_session::SpoolOwner::Item(item),
            output: output.clone(),
            preview: BoundedText::new("spool").unwrap(),
        }],
        at: harness.now(),
    };
    let plan = harness.session.recover(&input, &mut harness.ids).unwrap();
    let commit = harness.commit(plan);
    assert_atomic(
        &commit,
        item,
        StateKind::Interrupted,
        EventKind::WORKSPACE_ACTION_FINISHED,
    );
    let finished = commit
        .events()
        .iter()
        .find_map(|event| match typed(&event.record) {
            SessionEvent::WorkspaceActionFinished(event) => Some(*event),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        finished.end,
        WorkspaceActionEnd::Interrupted {
            effects: Effects::Possible
        }
    );
    // The crashed item's spool is its output, as for a tool call.
    assert_eq!(finished.output, Some(output));
    assert_eq!(finished.output_preview.as_str(), "spool");
}

#[test]
fn workspace_finish_without_the_item_change_is_refused() {
    let mut harness = Harness::new();
    let item = workspace_item(&mut harness);
    let event = action_end(item, WorkspaceActionEnd::Succeeded);
    let plan = harness.build(|builder, ids| {
        builder.event(
            hn_code_session::IdSource::event_id(ids)?,
            Actor::Master,
            event,
        )?;
        Ok(())
    });
    assert_eq!(rule_of(plan), Rule::CompletionMismatch);
}

#[test]
fn undelivered_steer_reverts_in_the_completion_commit() {
    let mut harness = Harness::new();
    let (item, _) = harness.start_turn();
    let steer = harness.item_id();
    let by = harness.by();
    let command = EnqueueCommand::new(
        Lane::Turn,
        turn_payload(),
        TurnOverrides::default(),
        Delivery::Steer,
    )
    .unwrap();
    let mutation = harness
        .session
        .queue()
        .enqueue(steer, &command, by)
        .unwrap();
    let plan = harness
        .build(|builder, _| {
            builder.queue(mutation);
            Ok(())
        })
        .unwrap();
    harness.commit(plan);
    let commit = harness.complete(item, CompletionPath::Completed);
    let reverted = commit
        .queue()
        .iter()
        .find(|write| write.mutation.item().id() == steer)
        .unwrap();
    assert_eq!(
        reverted.mutation.change(),
        work_queue::QueueChangeKind::RevertedToTurn
    );
}

#[test]
fn steer_delivery_writes_the_event_and_the_item_change_together() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let steer = harness.item_id();
    let by = harness.by();
    let command = EnqueueCommand::new(
        Lane::Turn,
        turn_payload(),
        TurnOverrides::default(),
        Delivery::Steer,
    )
    .unwrap();
    let mutation = harness
        .session
        .queue()
        .enqueue(steer, &command, by)
        .unwrap();
    let plan = harness
        .build(|builder, _| {
            builder.queue(mutation);
            Ok(())
        })
        .unwrap();
    harness.commit(plan);
    let at = harness.now();
    let plan = harness
        .session
        .deliver_steer(at, &|_| Ok(message()), &mut harness.ids)
        .unwrap();
    let commit = harness.commit(plan);
    assert_eq!(kinds(&commit), [EventKind::STEER_DELIVERED]);
    assert_eq!(
        commit.queue()[0].mutation.item().state().kind(),
        StateKind::Delivered
    );
    let message_row = harness
        .rows
        .messages
        .values()
        .find(|row| row.item_id == steer)
        .unwrap();
    assert_eq!(message_row.before_round, 1);
    assert_eq!(message_row.turn_id, turn);
}

#[test]
fn a_model_call_left_open_is_closed_by_the_completion() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    harness.open_round(turn);
    let commit = harness.complete(
        item,
        CompletionPath::Failed {
            class: FailureClass::ProviderTimeout,
            message: None,
            detail: None,
        },
    );
    assert_eq!(
        kinds(&commit),
        [EventKind::MODEL_CALL_COMPLETED, EventKind::TURN_FINISHED]
    );
}

#[test]
fn a_cut_off_path_fails_the_item_and_reports_no_effects() {
    use event_records::{OutputLimit, ReplyCut};
    let limit = ReplyCut::OutputLimit {
        output_tokens: 8_192,
        reasoning_tokens: 8_000,
        limit: OutputLimit::Profile { tokens: 8_192 },
    };
    for (cut, class) in [
        (limit, FailureClass::OutputLimit),
        (ReplyCut::ContentFilter, FailureClass::ContentFilter),
    ] {
        let mut harness = Harness::new();
        let (item, turn) = harness.start_turn();
        let round = harness.open_round(turn);
        harness.close_round(turn, round, FinishReason::MaxTokens);
        let commit = harness.complete(item, CompletionPath::CutOff { cut });
        assert_atomic(&commit, item, StateKind::Failed, EventKind::TURN_FINISHED);
        let end = turn_end(&commit).end;
        assert_eq!(end, TurnEnd::CutOff { cut });
        assert_eq!(end.item_failure(), Some(class));
        let row = &harness.rows.turns[&turn];
        assert_eq!(row.state, TurnState::CutOff);
        assert_eq!((row.failure_class, row.ending_effects), (None, None));
    }
}
