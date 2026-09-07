use crate::prelude::*;
use std::collections::BTreeMap;
use time_base::Timestamp;

fn timestamp(seconds: i64) -> Timestamp {
    Timestamp::from_unix_timestamp(seconds).unwrap()
}

fn summary(kind: QueueItemKind, state: QueueItemState) -> QueueItemSummary {
    QueueItemSummary::new(
        QueueItemId::new().unwrap(),
        SessionId::new().unwrap(),
        RequestId::new().unwrap(),
        kind,
        state,
        QueuePosition::INITIAL,
        QueueRevision::INITIAL,
        QueueRevision::INITIAL,
        timestamp(1),
        timestamp(1),
        None,
    )
}

fn execute_payload() -> QueueExecutePayload {
    QueueExecutePayload::try_new(
        "main",
        "HEAD",
        "printf",
        vec!["hello".into()],
        None,
        BTreeMap::new(),
        1000,
        1024,
    )
    .unwrap()
}

// -- state transitions --

#[test]
fn allowed_transitions_succeed() {
    assert_eq!(
        QueueItemState::Queued
            .transition(QueueItemState::Running)
            .unwrap(),
        QueueItemState::Running
    );
    assert_eq!(
        QueueItemState::Running
            .transition(QueueItemState::Succeeded)
            .unwrap(),
        QueueItemState::Succeeded
    );
    assert_eq!(
        QueueItemState::Running
            .transition(QueueItemState::Failed)
            .unwrap(),
        QueueItemState::Failed
    );
    assert_eq!(
        QueueItemState::Running
            .transition(QueueItemState::Unknown)
            .unwrap(),
        QueueItemState::Unknown
    );
    assert_eq!(
        QueueItemState::Queued
            .transition(QueueItemState::Cancelled)
            .unwrap(),
        QueueItemState::Cancelled
    );
}

#[test]
fn running_items_reject_move_replace_and_cancel_semantics() {
    // A running item cannot be cancelled, restarted, or re-queued.
    assert_eq!(
        QueueItemState::Running
            .transition(QueueItemState::Cancelled)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidQueue
    );
    assert_eq!(
        QueueItemState::Running
            .transition(QueueItemState::Queued)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidQueue
    );
    assert_eq!(
        QueueItemState::Running
            .transition(QueueItemState::Running)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidQueue
    );
}

#[test]
fn terminal_states_reject_every_transition() {
    for terminal in [
        QueueItemState::Succeeded,
        QueueItemState::Failed,
        QueueItemState::Cancelled,
        QueueItemState::Unknown,
    ] {
        assert!(terminal.is_terminal());
        for target in [
            QueueItemState::Queued,
            QueueItemState::Running,
            QueueItemState::Succeeded,
            QueueItemState::Failed,
            QueueItemState::Cancelled,
            QueueItemState::Unknown,
        ] {
            assert_eq!(
                terminal.transition(target).unwrap_err().kind(),
                ErrorKind::InvalidQueue,
                "{terminal:?} -> {target:?} must be rejected",
            );
        }
    }
}

#[test]
fn queued_items_reject_reaching_running_terminal_states_directly() {
    for target in [
        QueueItemState::Succeeded,
        QueueItemState::Failed,
        QueueItemState::Unknown,
    ] {
        assert_eq!(
            QueueItemState::Queued
                .transition(target)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidQueue
        );
    }
}

#[test]
fn state_spelling_round_trips() {
    for state in [
        QueueItemState::Queued,
        QueueItemState::Running,
        QueueItemState::Succeeded,
        QueueItemState::Failed,
        QueueItemState::Cancelled,
        QueueItemState::Unknown,
    ] {
        assert_eq!(state.as_str().parse::<QueueItemState>().unwrap(), state);
    }
    assert_eq!(
        "bogus".parse::<QueueItemState>().unwrap_err().kind(),
        ErrorKind::InvalidQueue
    );
}

#[test]
fn kind_spelling_round_trips() {
    for kind in [QueueItemKind::Message, QueueItemKind::Execute] {
        assert_eq!(kind.as_str().parse::<QueueItemKind>().unwrap(), kind);
    }
    assert_eq!(
        "bogus".parse::<QueueItemKind>().unwrap_err().kind(),
        ErrorKind::InvalidQueue
    );
}

// -- revisions, positions, sequences, fences --

#[test]
fn revisions_reject_zero_and_detect_overflow() {
    assert_eq!(
        QueueRevision::new(0).unwrap_err().kind(),
        ErrorKind::InvalidQueue
    );
    assert_eq!(QueueRevision::new(5).unwrap().value(), 5);
    assert_eq!(QueueRevision::INITIAL.next().unwrap().value(), 2);
    assert_eq!(
        QueueRevision::new(u64::MAX)
            .unwrap()
            .next()
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidQueue
    );
}

#[test]
fn positions_reject_zero_and_detect_overflow() {
    assert_eq!(
        QueuePosition::new(0).unwrap_err().kind(),
        ErrorKind::InvalidQueue
    );
    assert_eq!(QueuePosition::INITIAL.next().unwrap().value(), 2);
    assert_eq!(
        QueuePosition::new(u64::MAX)
            .unwrap()
            .next()
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidQueue
    );
}

#[test]
fn change_sequences_start_at_zero_and_detect_overflow() {
    assert_eq!(QueueChangeSequence::START.value(), 0);
    assert_eq!(QueueChangeSequence::new(7).next().unwrap().value(), 8);
    assert_eq!(
        QueueChangeSequence::new(u64::MAX)
            .next()
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidQueue
    );
}

#[test]
fn lease_fences_reject_zero_and_detect_overflow() {
    assert_eq!(
        QueueLeaseFence::new(0).unwrap_err().kind(),
        ErrorKind::InvalidQueue
    );
    assert_eq!(QueueLeaseFence::new(3).unwrap().next().unwrap().value(), 4);
    assert_eq!(
        QueueLeaseFence::new(u64::MAX)
            .unwrap()
            .next()
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidQueue
    );
}

#[test]
fn queue_position_and_item_id_give_a_total_stable_order() {
    let low = QueuePosition::new(1).unwrap();
    let high = QueuePosition::new(2).unwrap();
    let first = QueueItemId::new().unwrap();
    let second = QueueItemId::new().unwrap();
    assert!((low, first.into_uuid()) < (high, first.into_uuid()));
    assert!((low, first.into_uuid().to_string()) != (low, second.into_uuid().to_string()));
}

// -- payload validation --

#[test]
fn message_payload_rejects_empty_and_oversized_content() {
    assert_eq!(
        QueueItemPayload::message("").unwrap_err().kind(),
        ErrorKind::InvalidQueue
    );
    assert_eq!(
        QueueItemPayload::message("x".repeat(MAX_QUEUE_MESSAGE_BYTES + 1))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidQueue
    );
    let payload = QueueItemPayload::message("hello").unwrap();
    assert_eq!(payload.kind(), QueueItemKind::Message);
}

#[test]
fn execute_payload_accepts_a_well_formed_request() {
    let payload = execute_payload();
    assert_eq!(payload.workspace(), "main");
    assert_eq!(payload.revision(), "HEAD");
    assert_eq!(payload.program(), "printf");
    assert_eq!(payload.arguments(), ["hello"]);
    assert_eq!(payload.directory(), None);
    assert!(payload.environment().is_empty());
    assert_eq!(payload.timeout_ms(), 1000);
    assert_eq!(payload.output_limit(), 1024);
}

#[test]
fn execute_payload_rejects_empty_required_fields() {
    let error = QueueExecutePayload::try_new(
        "",
        "HEAD",
        "printf",
        Vec::new(),
        None,
        BTreeMap::new(),
        1000,
        1024,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidQueue);
}

#[test]
fn execute_payload_rejects_oversized_argument_lists() {
    let arguments = vec!["x".to_owned(); MAX_QUEUE_EXECUTE_ARGUMENTS + 1];
    let error = QueueExecutePayload::try_new(
        "main",
        "HEAD",
        "printf",
        arguments,
        None,
        BTreeMap::new(),
        1000,
        1024,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidQueue);
}

#[test]
fn execute_payload_rejects_oversized_environment_maps() {
    let environment: BTreeMap<String, String> = (0..MAX_QUEUE_EXECUTE_ENVIRONMENT + 1)
        .map(|index| (format!("KEY{index}"), "value".to_owned()))
        .collect();
    let error = QueueExecutePayload::try_new(
        "main",
        "HEAD",
        "printf",
        Vec::new(),
        None,
        environment,
        1000,
        1024,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidQueue);
}

#[test]
fn execute_payload_rejects_environment_keys_containing_equals() {
    let mut environment = BTreeMap::new();
    environment.insert("BAD=KEY".to_owned(), "value".to_owned());
    let error = QueueExecutePayload::try_new(
        "main",
        "HEAD",
        "printf",
        Vec::new(),
        None,
        environment,
        1000,
        1024,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidQueue);
}

#[test]
fn execute_payload_rejects_zero_and_oversized_timeout() {
    for timeout_ms in [0, MAX_QUEUE_EXECUTE_TIMEOUT_MS + 1] {
        let error = QueueExecutePayload::try_new(
            "main",
            "HEAD",
            "printf",
            Vec::new(),
            None,
            BTreeMap::new(),
            timeout_ms,
            1024,
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidQueue);
    }
}

#[test]
fn execute_payload_rejects_zero_and_oversized_output_limit() {
    for output_limit in [0, MAX_QUEUE_EXECUTE_OUTPUT_BYTES + 1] {
        let error = QueueExecutePayload::try_new(
            "main",
            "HEAD",
            "printf",
            Vec::new(),
            None,
            BTreeMap::new(),
            1000,
            output_limit,
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidQueue);
    }
}

// -- item detail kind consistency --

#[test]
fn item_detail_rejects_a_payload_kind_mismatch() {
    let mismatched_summary = summary(QueueItemKind::Execute, QueueItemState::Queued);
    let error = QueueItemDetail::new(mismatched_summary, QueueItemPayload::message("hi").unwrap())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidQueue);
}

#[test]
fn item_detail_accepts_a_matching_payload_kind() {
    let matching_summary = summary(QueueItemKind::Execute, QueueItemState::Queued);
    let detail = QueueItemDetail::new(
        matching_summary,
        QueueItemPayload::Execute(execute_payload()),
    )
    .unwrap();
    assert_eq!(detail.payload().kind(), QueueItemKind::Execute);
}

// -- bounded pages --

#[test]
fn list_page_rejects_oversized_item_counts() {
    let items: Vec<_> = (0..MAX_QUEUE_LIST_PAGE_ITEMS + 1)
        .map(|_| summary(QueueItemKind::Message, QueueItemState::Queued))
        .collect();
    let error = QueueListPage::new(items, QueueRevision::INITIAL, false).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidQueue);
}

#[test]
fn list_page_accepts_a_bounded_page() {
    let items = vec![
        summary(QueueItemKind::Message, QueueItemState::Queued),
        summary(QueueItemKind::Execute, QueueItemState::Running),
    ];
    let page = QueueListPage::new(items, QueueRevision::new(3).unwrap(), true).unwrap();
    assert_eq!(page.items().len(), 2);
    assert_eq!(page.queue_revision().value(), 3);
    assert!(page.has_more());
}

#[test]
fn change_page_rejects_oversized_change_counts() {
    let changes: Vec<_> = (1..=MAX_QUEUE_CHANGE_PAGE_ITEMS + 1)
        .map(|sequence| {
            QueueChange::new(
                QueueChangeSequence::new(sequence as u64),
                summary(QueueItemKind::Message, QueueItemState::Queued),
            )
        })
        .collect();
    let error = QueueChangePage::new(changes, false).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidQueue);
}

#[test]
fn change_page_rejects_unordered_or_duplicate_sequences() {
    let out_of_order = vec![
        QueueChange::new(
            QueueChangeSequence::new(2),
            summary(QueueItemKind::Message, QueueItemState::Queued),
        ),
        QueueChange::new(
            QueueChangeSequence::new(1),
            summary(QueueItemKind::Message, QueueItemState::Queued),
        ),
    ];
    assert_eq!(
        QueueChangePage::new(out_of_order, false)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidQueue
    );

    let duplicate = vec![
        QueueChange::new(
            QueueChangeSequence::new(1),
            summary(QueueItemKind::Message, QueueItemState::Queued),
        ),
        QueueChange::new(
            QueueChangeSequence::new(1),
            summary(QueueItemKind::Message, QueueItemState::Queued),
        ),
    ];
    assert_eq!(
        QueueChangePage::new(duplicate, false).unwrap_err().kind(),
        ErrorKind::InvalidQueue
    );
}

#[test]
fn change_page_accepts_strictly_ascending_sequences() {
    let changes = vec![
        QueueChange::new(
            QueueChangeSequence::new(1),
            summary(QueueItemKind::Message, QueueItemState::Queued),
        ),
        QueueChange::new(
            QueueChangeSequence::new(2),
            summary(QueueItemKind::Message, QueueItemState::Queued),
        ),
    ];
    let page = QueueChangePage::new(changes, false).unwrap();
    assert_eq!(page.changes().len(), 2);
    assert!(!page.has_more());
}

// -- enqueue/claim/completion round trips --

#[test]
fn enqueue_result_reports_replay_status() {
    let detail = QueueItemDetail::new(
        summary(QueueItemKind::Message, QueueItemState::Queued),
        QueueItemPayload::message("hi").unwrap(),
    )
    .unwrap();
    let result = QueueEnqueueResult::new(detail.clone(), true);
    assert!(result.replayed());
    assert_eq!(result.item(), &detail);
}

#[test]
fn claim_carries_its_fence_and_lease_deadline() {
    let detail = QueueItemDetail::new(
        summary(QueueItemKind::Execute, QueueItemState::Running),
        QueueItemPayload::Execute(execute_payload()),
    )
    .unwrap();
    let claim = QueueClaim::new(
        detail,
        QueueWorkerId::new("worker-1").unwrap(),
        QueueLeaseFence::new(9).unwrap(),
        timestamp(60),
    );
    assert_eq!(claim.worker_id().as_str(), "worker-1");
    assert_eq!(claim.fence().value(), 9);
    assert_eq!(claim.lease_until().unix_timestamp(), 60);
}

#[test]
fn worker_id_rejects_empty_and_oversized_values() {
    assert_eq!(
        QueueWorkerId::new("").unwrap_err().kind(),
        ErrorKind::InvalidQueue
    );
    assert_eq!(
        QueueWorkerId::new("x".repeat(257)).unwrap_err().kind(),
        ErrorKind::InvalidQueue
    );
}

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn queue_domain_types_are_thread_safe() {
    assert_send_sync::<QueueItemId>();
    assert_send_sync::<QueueRevision>();
    assert_send_sync::<QueuePosition>();
    assert_send_sync::<QueueChangeSequence>();
    assert_send_sync::<QueueLeaseFence>();
    assert_send_sync::<QueueWorkerId>();
    assert_send_sync::<QueueItemKind>();
    assert_send_sync::<QueueItemState>();
    assert_send_sync::<QueueItemPayload>();
    assert_send_sync::<QueueItemSummary>();
    assert_send_sync::<QueueItemDetail>();
    assert_send_sync::<QueueListPage>();
    assert_send_sync::<QueueChangePage>();
    assert_send_sync::<QueueClaim>();
}
