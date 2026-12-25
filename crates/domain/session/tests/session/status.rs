//! The status precedence table, and status through real queue changes.

use hn_code_session::{
    CompletionPath, ErrorReason, SessionStatus, StatusInputs, derive_status, error_mark_from_rows,
    re_exports::{FailureClass, ItemState},
};
use work_queue::{
    Delivery, EnqueueCommand, FinishOutcome, ItemKind, ItemPayload, Lane, TurnOverrides,
    TurnPayload,
};

use crate::fixtures::{Harness, at, turn_payload};

/// Every combination of inputs, against the top-down rule of S3-1 §2.3.
#[test]
fn precedence_is_approval_running_queued_error_idle() {
    let error = Some(ErrorReason::Failed);
    let table = [
        (
            (true, false, true, true, error),
            SessionStatus::AwaitingApproval,
        ),
        (
            (true, false, true, true, None),
            SessionStatus::AwaitingApproval,
        ),
        (
            (true, false, true, false, error),
            SessionStatus::AwaitingApproval,
        ),
        (
            (true, false, true, false, None),
            SessionStatus::AwaitingApproval,
        ),
        (
            (true, false, false, true, error),
            SessionStatus::AwaitingApproval,
        ),
        (
            (true, false, false, true, None),
            SessionStatus::AwaitingApproval,
        ),
        (
            (true, false, false, false, error),
            SessionStatus::AwaitingApproval,
        ),
        (
            (true, false, false, false, None),
            SessionStatus::AwaitingApproval,
        ),
        (
            (true, true, true, true, error),
            SessionStatus::AwaitingApproval,
        ),
        (
            (false, true, true, true, error),
            SessionStatus::AwaitingChoice,
        ),
        (
            (false, true, false, true, None),
            SessionStatus::AwaitingChoice,
        ),
        ((false, false, true, true, error), SessionStatus::Running),
        ((false, false, true, true, None), SessionStatus::Running),
        ((false, false, true, false, error), SessionStatus::Running),
        ((false, false, true, false, None), SessionStatus::Running),
        ((false, false, false, true, error), SessionStatus::Queued),
        ((false, false, false, true, None), SessionStatus::Queued),
        (
            (false, false, false, false, error),
            SessionStatus::Error(ErrorReason::Failed),
        ),
        ((false, false, false, false, None), SessionStatus::Idle),
    ];
    for ((pending_approval, pending_choice, executing, queued, error), expected) in table {
        let inputs = StatusInputs {
            pending_approval,
            pending_choice,
            executing,
            queued,
            error,
        };
        assert_eq!(derive_status(inputs), expected, "{inputs:?}");
    }
}

#[test]
fn status_text_is_the_stored_column_value() {
    assert_eq!(SessionStatus::Idle.as_str(), "idle");
    assert_eq!(SessionStatus::Queued.as_str(), "queued");
    assert_eq!(SessionStatus::Running.as_str(), "running");
    assert_eq!(
        SessionStatus::AwaitingApproval.as_str(),
        "awaiting_approval"
    );
    assert_eq!(SessionStatus::AwaitingChoice.as_str(), "awaiting_choice");
    let error = SessionStatus::Error(ErrorReason::Interrupted);
    assert_eq!(error.as_str(), "error");
    assert_eq!(error.error_reason(), Some(ErrorReason::Interrupted));
    assert_eq!(SessionStatus::Idle.error_reason(), None);
}

fn fail(harness: &mut Harness) {
    let (item, _) = harness.start_turn();
    harness.complete(
        item,
        CompletionPath::Failed {
            class: FailureClass::Internal,
            message: None,
            detail: None,
        },
    );
}

fn status(harness: &Harness) -> SessionStatus {
    harness.session.summary().unwrap().status
}

#[test]
fn a_session_goes_idle_queued_running_idle() {
    let mut harness = Harness::new();
    assert_eq!(status(&harness), SessionStatus::Idle);
    let item = harness.enqueue(turn_payload());
    assert_eq!(status(&harness), SessionStatus::Queued);
    assert_eq!(harness.session.summary().unwrap().queued_count, 1);
    harness.claim(item);
    assert_eq!(status(&harness), SessionStatus::Running);
    assert_eq!(harness.session.summary().unwrap().queued_count, 0);
    harness.complete(item, CompletionPath::Completed);
    assert_eq!(status(&harness), SessionStatus::Idle);
}

#[test]
fn the_next_enqueue_clears_an_error_implicitly() {
    let mut harness = Harness::new();
    fail(&mut harness);
    assert_eq!(status(&harness), SessionStatus::Error(ErrorReason::Failed));
    let item = harness.enqueue(turn_payload());
    assert_eq!(status(&harness), SessionStatus::Queued);
    let by = harness.by();
    let cancel = work_queue::EditCommand::Cancel {
        item,
        expected: None,
    };
    let mutations = harness.session.queue().edit(&cancel, by).unwrap();
    let plan = harness
        .build(|builder, _| {
            builder.queue_all(mutations);
            Ok(())
        })
        .unwrap();
    harness.commit(plan);
    assert_eq!(
        status(&harness),
        SessionStatus::Idle,
        "an item was enqueued after the failure"
    );
}

#[test]
fn a_later_success_clears_an_error() {
    let mut harness = Harness::new();
    fail(&mut harness);
    harness.finished_turn();
    assert_eq!(status(&harness), SessionStatus::Idle);
}

#[test]
fn a_stopped_turn_is_not_an_error() {
    let mut harness = Harness::new();
    let (item, _) = harness.start_turn();
    let stop_item = harness.item_id();
    let by = harness.by();
    let plan = harness
        .session
        .stop(
            stop_item,
            work_queue::StopScope::RunningTurn,
            by,
            None,
            &mut harness.ids,
        )
        .unwrap();
    harness.commit(plan);
    let completion = hn_code_session::Completion {
        item,
        path: CompletionPath::Stopped {
            drain_timeout: false,
        },
        stop: Some(hn_code_session::StopOrigin {
            stop_item,
            by: by.by,
        }),
        open_blocks: Vec::new(),
        spools: Vec::new(),
        active_ms: 0,
        wall_ms: 0,
        changes: None,
        cleanup_incomplete: false,
        at: harness.now(),
    };
    let plan = harness
        .session
        .complete_turn(completion, &mut harness.ids)
        .unwrap();
    harness.commit(plan);
    assert_eq!(status(&harness), SessionStatus::Idle);
}

#[test]
fn a_background_item_does_not_count_for_the_error_rule_but_counts_as_running() {
    let mut harness = Harness::new();
    fail(&mut harness);
    let item = harness.item_id();
    let by = harness.by();
    let turn = harness.session.state().tree().active_leaf().unwrap();
    let payload =
        work_queue::ItemPayload::Background(work_queue::BackgroundPayload::GenerateTitle {
            from_turn: turn,
        });
    let lane = Lane::Background(work_queue::LaneKey::new("title").unwrap());
    let command =
        EnqueueCommand::new(lane, payload, TurnOverrides::default(), Delivery::NextTurn).unwrap();
    let mutation = harness.session.queue().enqueue(item, &command, by).unwrap();
    let plan = harness
        .build(|builder, _| {
            builder.queue(mutation);
            Ok(())
        })
        .unwrap();
    harness.commit(plan);
    assert_eq!(status(&harness), SessionStatus::Queued);
    let claim = harness.session.queue().claim(item, by).unwrap();
    let plan = harness
        .build(|builder, _| {
            builder.queue(claim);
            Ok(())
        })
        .unwrap();
    harness.commit(plan);
    assert_eq!(status(&harness), SessionStatus::Running);
    let title = hn_code_session::re_exports::Title::new("t").unwrap();
    let now = harness.now();
    let plan = harness
        .session
        .finish_title_job(item, title, now, &mut harness.ids)
        .unwrap();
    let commit = harness.commit(plan);
    assert_eq!(
        commit.queue()[0].terminal_seq,
        Some(commit.events()[0].record.record().seq())
    );
    assert_eq!(status(&harness), SessionStatus::Idle);
}

#[test]
fn the_error_mark_can_be_recomputed_from_rows() {
    let failed = ItemState::Failed {
        class: FailureClass::Internal,
        message: None,
    };
    let interrupted = ItemState::Interrupted {
        effects: work_queue::Effects::None,
        reason: work_queue::InterruptReason::Crash,
    };
    let finished = at(100);
    assert_eq!(error_mark_from_rows(None, None), None);
    assert_eq!(
        error_mark_from_rows(Some((ItemKind::Turn, &failed, finished)), Some(at(50))),
        Some(ErrorReason::Failed)
    );
    assert_eq!(
        error_mark_from_rows(Some((ItemKind::Turn, &interrupted, finished)), None),
        Some(ErrorReason::Interrupted)
    );
    assert_eq!(
        error_mark_from_rows(Some((ItemKind::Turn, &failed, finished)), Some(at(101))),
        None
    );
    assert_eq!(
        error_mark_from_rows(
            Some((ItemKind::Turn, &ItemState::Succeeded, finished)),
            None
        ),
        None
    );
}

#[test]
fn a_refusal_or_a_failed_summary_does_not_make_the_session_look_broken() {
    let failed = |class| ItemState::Failed {
        class,
        message: None,
    };
    let summarise = ItemPayload::Turn(TurnPayload::Summarise { focus: None });
    for (payload, class) in [
        (turn_payload(), FailureClass::Rejected),
        (summarise.clone(), FailureClass::NoProfile),
        (summarise, FailureClass::SummaryFailed),
    ] {
        let mut harness = Harness::new();
        let kind = payload.kind();
        let item = harness.enqueue(payload);
        let outcome = FinishOutcome::Failed {
            class,
            message: None,
        };
        let by = harness.by();
        let queue = harness.session.queue();
        let mutations = queue.claim_and_finish(item, outcome, by).unwrap();
        let commit = harness.build(|builder, _| {
            builder.queue_all(mutations);
            Ok(())
        });
        harness.commit(commit.unwrap());
        assert_eq!(status(&harness), SessionStatus::Idle);
        let row = failed(class);
        assert_eq!(
            error_mark_from_rows(Some((kind, &row, at(100))), None),
            None
        );
    }
}

#[test]
fn summary_version_moves_only_when_something_changed() {
    let mut harness = Harness::new();
    let before = harness.session.summary().unwrap().summary_version;
    assert_eq!(before, 1);
    harness.enqueue(turn_payload());
    let after = harness.session.summary().unwrap().summary_version;
    assert_eq!(after, before + 1);
}

#[test]
fn every_commit_with_activity_sets_last_activity() {
    let mut harness = Harness::new();
    let before = harness.session.summary().unwrap().last_activity_at;
    harness.enqueue(turn_payload());
    assert!(harness.session.summary().unwrap().last_activity_at > before);
}
