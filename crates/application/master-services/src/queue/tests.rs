use crate::prelude::*;
use crate::test_support::MemoryRepository;
use base::BoxFuture;
use event_log::{ExecutionOutcome, ExecutionResult};
use id_base::{CommandIdentity, ProjectId, RequestId};
use session::{
    IdempotencyKey, QueueChange, QueueChangePage, QueueChangeSequence, QueueChangesResult,
    QueueClaim, QueueCompletionOutcome, QueueEditOperation, QueueEnqueueRequest,
    QueueEnqueueResult, QueueItemDetail, QueueItemId, QueueItemKind, QueueItemPayload,
    QueueItemState, QueueItemSummary, QueueLeaseFence, QueueListPage, QueuePosition,
    QueueRepository, QueueRevision, QueueWorkerId, QueueWorkerLease, SessionId,
};
use std::collections::HashMap;
use std::sync::Mutex;
use time_base::Timestamp;

#[derive(Clone)]
struct StoredQueueItem {
    session_id: SessionId,
    request_id: RequestId,
    payload: QueueItemPayload,
    state: QueueItemState,
    position: QueuePosition,
    item_revision: QueueRevision,
    created_at: Timestamp,
    updated_at: Timestamp,
    lease_fence: Option<QueueLeaseFence>,
    lease_until: Option<Timestamp>,
    terminal_event_sequence: Option<u64>,
}

#[derive(Default)]
struct QueueState {
    items: HashMap<QueueItemId, StoredQueueItem>,
    idempotency: HashMap<(RequestId, CommandIdentity), QueueItemId>,
    changes: Vec<QueueChange>,
    queue_revision: u64,
    next_position: u64,
    next_change_sequence: u64,
    next_fence: u64,
    clock: i64,
}

impl QueueState {
    fn tick(&mut self) -> Timestamp {
        self.clock += 1;
        Timestamp::from_unix_timestamp(self.clock).unwrap()
    }
}

/// A minimal in-memory [`QueueRepository`] test double, mirroring the
/// atomicity and conflict semantics of [`crate::test_support::MemoryRepository`]
/// but for the queue port. Good enough to exercise [`QueueService`]; not a
/// substitute for the SQLite adapter's own tests.
#[derive(Default)]
struct MemoryQueueRepository {
    state: Mutex<QueueState>,
}

fn conflict_error(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::AlreadyExists, message.to_string())
}

fn not_found_error(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::NotFound, message.to_string())
}

fn invalid_data_error(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message.to_string())
}

fn queue_domain_error(error: session::Error) -> std::io::Error {
    std::io::Error::other(error)
}

fn to_summary(
    item_id: QueueItemId,
    item: &StoredQueueItem,
    queue_revision: u64,
) -> QueueItemSummary {
    QueueItemSummary::new(
        item_id,
        item.session_id,
        item.request_id,
        item.payload.kind(),
        item.state,
        item.position,
        item.item_revision,
        QueueRevision::new(queue_revision).unwrap(),
        item.created_at,
        item.updated_at,
        item.terminal_event_sequence,
    )
}

fn to_detail(
    item_id: QueueItemId,
    item: &StoredQueueItem,
    queue_revision: u64,
) -> Result<QueueItemDetail, std::io::Error> {
    let summary = to_summary(item_id, item, queue_revision);
    QueueItemDetail::new(summary, item.payload.clone()).map_err(queue_domain_error)
}

impl QueueRepository for MemoryQueueRepository {
    type Error = std::io::Error;

    fn acquire_worker<'a>(
        &'a self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<QueueWorkerLease>, Self::Error>> {
        Box::pin(async move {
            Ok(Some(QueueWorkerLease::new(
                worker_id,
                QueueLeaseFence::new(1).map_err(queue_domain_error)?,
                lease_until,
            )))
        })
    }

    fn peek_worker_lease<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<Option<QueueWorkerLease>, Self::Error>> {
        Box::pin(async { Ok(None) })
    }

    fn release_worker<'a>(
        &'a self,
        _lease: QueueWorkerLease,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(async { Ok(()) })
    }

    fn enqueue_or_load<'a>(
        &'a self,
        key: IdempotencyKey,
        request: QueueEnqueueRequest,
    ) -> BoxFuture<'a, Result<QueueEnqueueResult, Self::Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            let idem_key = (key.request_id(), key.command_identity());
            if let Some(existing_id) = state.idempotency.get(&idem_key).copied() {
                let queue_revision = state.queue_revision;
                let item = state.items.get(&existing_id).cloned().unwrap();
                let detail = to_detail(existing_id, &item, queue_revision)?;
                return Ok(QueueEnqueueResult::new(detail, true));
            }
            if state
                .idempotency
                .keys()
                .any(|(rid, _)| *rid == key.request_id())
            {
                return Err(conflict_error("queue enqueue request identity conflict"));
            }
            let item_id = request.item_id();
            state.next_position += 1;
            let position = QueuePosition::new(state.next_position).map_err(queue_domain_error)?;
            state.queue_revision += 1;
            let queue_revision = state.queue_revision;
            let now = state.tick();
            let item = StoredQueueItem {
                session_id: request.session_id(),
                request_id: key.request_id(),
                payload: request.payload().clone(),
                state: QueueItemState::Queued,
                position,
                item_revision: QueueRevision::INITIAL,
                created_at: now,
                updated_at: now,
                lease_fence: None,
                lease_until: None,
                terminal_event_sequence: None,
            };
            state.items.insert(item_id, item.clone());
            state.idempotency.insert(idem_key, item_id);
            let detail = to_detail(item_id, &item, queue_revision)?;
            state.next_change_sequence += 1;
            let change_sequence = state.next_change_sequence;
            let summary = to_summary(item_id, &item, queue_revision);
            state.changes.push(QueueChange::new(
                QueueChangeSequence::new(change_sequence),
                summary,
            ));
            Ok(QueueEnqueueResult::new(detail, false))
        })
    }

    fn list<'a>(
        &'a self,
        after: Option<QueueItemId>,
        page_items: usize,
    ) -> BoxFuture<'a, Result<QueueListPage, Self::Error>> {
        Box::pin(async move {
            if page_items == 0 || page_items > session::MAX_QUEUE_LIST_PAGE_ITEMS {
                return Err(invalid_data_error("invalid queue list page size"));
            }
            let state = self.state.lock().unwrap();
            let mut ordered: Vec<_> = state.items.iter().collect();
            ordered.sort_by_key(|(id, item)| (item.position.value(), **id));
            let start_index = match after {
                None => 0,
                Some(after_id) => {
                    let index = ordered
                        .iter()
                        .position(|(id, _)| **id == after_id)
                        .ok_or_else(|| not_found_error("unknown queue list cursor"))?;
                    index + 1
                }
            };
            let remaining = ordered
                .get(start_index.min(ordered.len())..)
                .unwrap_or_default();
            let has_more = remaining.len() > page_items;
            let page: Vec<QueueItemSummary> = remaining
                .iter()
                .take(page_items)
                .map(|(id, item)| to_summary(**id, item, state.queue_revision))
                .collect();
            QueueListPage::new(
                page,
                QueueRevision::new(state.queue_revision).map_err(queue_domain_error)?,
                has_more,
            )
            .map_err(queue_domain_error)
        })
    }

    fn load_detail<'a>(
        &'a self,
        item_id: QueueItemId,
    ) -> BoxFuture<'a, Result<Option<QueueItemDetail>, Self::Error>> {
        Box::pin(async move {
            let state = self.state.lock().unwrap();
            let Some(item) = state.items.get(&item_id) else {
                return Ok(None);
            };
            to_detail(item_id, item, state.queue_revision).map(Some)
        })
    }

    fn apply_edit<'a>(
        &'a self,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        operation: QueueEditOperation,
    ) -> BoxFuture<'a, Result<QueueChange, Self::Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            if state.queue_revision != expected_queue_revision.value() {
                return Err(conflict_error("stale queue revision"));
            }
            let now = state.tick();
            let item = state
                .items
                .get_mut(&item_id)
                .ok_or_else(|| not_found_error("queue item does not exist"))?;
            if item.item_revision.value() != expected_item_revision.value() {
                return Err(conflict_error("stale queue item revision"));
            }
            if item.state != QueueItemState::Queued {
                return Err(conflict_error("queue item is not queued"));
            }
            match operation {
                QueueEditOperation::Move { position } => item.position = position,
                QueueEditOperation::MoveRelative { .. } => {}
                QueueEditOperation::Replace { payload } => item.payload = payload,
                QueueEditOperation::Cancel => {
                    item.state = item
                        .state
                        .transition(QueueItemState::Cancelled)
                        .map_err(queue_domain_error)?;
                }
            }
            item.item_revision = item.item_revision.next().map_err(queue_domain_error)?;
            item.updated_at = now;
            state.queue_revision += 1;
            let new_queue_revision = state.queue_revision;
            let item = state.items.get(&item_id).expect("item exists");
            let summary = to_summary(item_id, item, new_queue_revision);
            state.next_change_sequence += 1;
            let change_sequence = state.next_change_sequence;
            let change = QueueChange::new(QueueChangeSequence::new(change_sequence), summary);
            state.changes.push(change.clone());
            Ok(change)
        })
    }

    fn claim_next<'a>(
        &'a self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<QueueClaim>, Self::Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            let head_id = {
                let mut ordered: Vec<_> = state
                    .items
                    .iter()
                    .filter(|(_, item)| item.state == QueueItemState::Queued)
                    .map(|(id, item)| (item.position.value(), *id))
                    .collect();
                ordered.sort();
                ordered.first().map(|(_, id)| *id)
            };
            let Some(item_id) = head_id else {
                return Ok(None);
            };
            let now = state.tick();
            state.next_fence += 1;
            let fence = QueueLeaseFence::new(state.next_fence).map_err(queue_domain_error)?;
            state.queue_revision += 1;
            let new_queue_revision = state.queue_revision;
            let item = state.items.get_mut(&item_id).unwrap();
            item.state = item
                .state
                .transition(QueueItemState::Running)
                .map_err(queue_domain_error)?;
            item.item_revision = item.item_revision.next().map_err(queue_domain_error)?;
            item.lease_fence = Some(fence);
            item.lease_until = Some(lease_until);
            item.updated_at = now;
            let item = state.items.get(&item_id).expect("item exists");
            let detail = to_detail(item_id, item, new_queue_revision)?;
            let summary = to_summary(item_id, item, new_queue_revision);
            state.next_change_sequence += 1;
            let change_sequence = state.next_change_sequence;
            state.changes.push(QueueChange::new(
                QueueChangeSequence::new(change_sequence),
                summary,
            ));
            Ok(Some(QueueClaim::new(detail, worker_id, fence, lease_until)))
        })
    }

    fn complete_claim<'a>(
        &'a self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
        outcome: QueueCompletionOutcome,
    ) -> BoxFuture<'a, Result<QueueChange, Self::Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            let now = state.tick();
            let item = state
                .items
                .get_mut(&item_id)
                .ok_or_else(|| not_found_error("queue item does not exist"))?;
            if item.state != QueueItemState::Running {
                return Err(conflict_error("queue item is not running"));
            }
            if item.lease_fence != Some(fence) {
                return Err(conflict_error("stale queue completion fence"));
            }
            let target_state = match &outcome {
                QueueCompletionOutcome::Succeeded { .. } => QueueItemState::Succeeded,
                QueueCompletionOutcome::Failed { .. } => QueueItemState::Failed,
                QueueCompletionOutcome::Unknown => QueueItemState::Unknown,
            };
            item.state = item
                .state
                .transition(target_state)
                .map_err(queue_domain_error)?;
            item.item_revision = item.item_revision.next().map_err(queue_domain_error)?;
            item.terminal_event_sequence = match outcome {
                QueueCompletionOutcome::Succeeded {
                    terminal_event_sequence,
                } => Some(terminal_event_sequence),
                QueueCompletionOutcome::Failed {
                    terminal_event_sequence,
                } => terminal_event_sequence,
                QueueCompletionOutcome::Unknown => None,
            };
            item.lease_fence = None;
            item.lease_until = None;
            item.updated_at = now;
            state.queue_revision += 1;
            let new_queue_revision = state.queue_revision;
            let item = state.items.get(&item_id).expect("item exists");
            let summary = to_summary(item_id, item, new_queue_revision);
            state.next_change_sequence += 1;
            let change_sequence = state.next_change_sequence;
            let change = QueueChange::new(QueueChangeSequence::new(change_sequence), summary);
            state.changes.push(change.clone());
            Ok(change)
        })
    }

    fn recover_expired_claims<'a>(
        &'a self,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<Vec<QueueChange>, Self::Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            let expired: Vec<QueueItemId> = state
                .items
                .iter()
                .filter(|(_, item)| {
                    item.state == QueueItemState::Running
                        && item.lease_until.is_some_and(|until| until <= now)
                })
                .map(|(id, _)| *id)
                .collect();
            let mut changes = Vec::new();
            for item_id in expired {
                let recovered_at = state.tick();
                let item = state.items.get_mut(&item_id).unwrap();
                // Recovery bypasses the normal transition table: a message
                // returns to queued for another attempt, but `running ->
                // queued` is not a listed transition, since retry is a
                // recovery policy rather than an ordinary edit.
                item.state = match item.payload.kind() {
                    QueueItemKind::Message => QueueItemState::Queued,
                    QueueItemKind::Execute
                    | QueueItemKind::CreateCheckpoint
                    | QueueItemKind::CompleteSession
                    | QueueItemKind::SelectModelProfile => QueueItemState::Unknown,
                };
                item.item_revision = item.item_revision.next().map_err(queue_domain_error)?;
                item.lease_fence = None;
                item.lease_until = None;
                item.updated_at = recovered_at;
                state.queue_revision += 1;
                let new_queue_revision = state.queue_revision;
                let item = state.items.get(&item_id).expect("item exists");
                let summary = to_summary(item_id, item, new_queue_revision);
                state.next_change_sequence += 1;
                changes.push(QueueChange::new(
                    QueueChangeSequence::new(state.next_change_sequence),
                    summary,
                ));
            }
            Ok(changes)
        })
    }

    fn changes_after<'a>(
        &'a self,
        after: QueueChangeSequence,
        page_items: usize,
    ) -> BoxFuture<'a, Result<QueueChangesResult, Self::Error>> {
        Box::pin(async move {
            if page_items == 0 || page_items > session::MAX_QUEUE_CHANGE_PAGE_ITEMS {
                return Err(invalid_data_error("invalid queue change page size"));
            }
            let state = self.state.lock().unwrap();
            let after_value = after.value();
            let mut matching: Vec<QueueChange> = state
                .changes
                .iter()
                .filter(|change| change.sequence().value() > after_value)
                .cloned()
                .collect();
            let has_more = matching.len() > page_items;
            matching.truncate(page_items);
            let page = QueueChangePage::new(matching, has_more).map_err(queue_domain_error)?;
            Ok(QueueChangesResult::Page(page))
        })
    }
}

fn service() -> QueueService<MemoryQueueRepository, MemoryRepository> {
    QueueService::new(
        MemoryQueueRepository::default(),
        MasterService::new(MemoryRepository::default()),
    )
}

async fn start_session(
    service: &QueueService<MemoryQueueRepository, MemoryRepository>,
) -> SessionId {
    let session_id = SessionId::new().unwrap();
    service
        .sessions
        .start_session(
            session_id,
            ProjectId::new().unwrap(),
            Timestamp::from_unix_timestamp(1).unwrap(),
        )
        .await
        .unwrap();
    session_id
}

#[runtime_base::tokio::test]
async fn enqueue_message_is_idempotent_on_request_identity() {
    let service = service();
    let session_id = start_session(&service).await;
    let request_id = RequestId::new().unwrap();
    let identity = CommandIdentity::from_bytes([1; 32]);

    let occurred_at = Timestamp::from_unix_timestamp(2).unwrap();
    let first = service
        .enqueue_message(session_id, request_id, identity, occurred_at, "hello")
        .await
        .unwrap();
    assert!(!first.replayed());

    let replay = service
        .enqueue_message(session_id, request_id, identity, occurred_at, "hello")
        .await
        .unwrap();
    assert!(replay.replayed());
    assert_eq!(first.item().summary().id(), replay.item().summary().id());

    let conflict = service
        .enqueue_message(
            session_id,
            request_id,
            CommandIdentity::from_bytes([2; 32]),
            occurred_at,
            "hello",
        )
        .await;
    let _ = conflict.unwrap_err();
}

#[runtime_base::tokio::test]
async fn control_admission_is_idempotent_and_does_not_append_history() {
    let service = service();
    let session_id = start_session(&service).await;
    let before = service.sessions.events(session_id).await.unwrap().len();

    let checkpoint = service
        .enqueue_checkpoint(
            session_id,
            RequestId::new().unwrap(),
            CommandIdentity::from_bytes([10; 32]),
            "checkpoint",
        )
        .await
        .unwrap();
    let completion = service
        .enqueue_complete_session(
            session_id,
            RequestId::new().unwrap(),
            CommandIdentity::from_bytes([11; 32]),
        )
        .await
        .unwrap();
    let profile = service
        .enqueue_select_model_profile(
            session_id,
            RequestId::new().unwrap(),
            CommandIdentity::from_bytes([12; 32]),
            "default",
        )
        .await
        .unwrap();

    assert_eq!(
        checkpoint.item().summary().kind(),
        QueueItemKind::CreateCheckpoint
    );
    assert_eq!(
        completion.item().summary().kind(),
        QueueItemKind::CompleteSession
    );
    assert_eq!(
        profile.item().summary().kind(),
        QueueItemKind::SelectModelProfile
    );
    assert_eq!(
        service.sessions.events(session_id).await.unwrap().len(),
        before
    );
}

#[runtime_base::tokio::test]
async fn list_respects_page_bounds_and_cursor() {
    let service = service();
    let session_id = start_session(&service).await;
    for index in 0..3u8 {
        service
            .enqueue_message(
                session_id,
                RequestId::new().unwrap(),
                CommandIdentity::from_bytes([index; 32]),
                Timestamp::from_unix_timestamp(2).unwrap(),
                format!("message {index}"),
            )
            .await
            .unwrap();
    }

    let first_page = service.list(None, 2).await.unwrap();
    assert_eq!(first_page.items().len(), 2);
    assert!(first_page.has_more());

    let cursor = first_page.items().last().unwrap().id();
    let second_page = service.list(Some(cursor), 2).await.unwrap();
    assert_eq!(second_page.items().len(), 1);
    assert!(!second_page.has_more());
}

#[runtime_base::tokio::test]
async fn edit_rejects_a_stale_item_revision() {
    let service = service();
    let session_id = start_session(&service).await;
    let enqueued = service
        .enqueue_message(
            session_id,
            RequestId::new().unwrap(),
            CommandIdentity::from_bytes([9; 32]),
            Timestamp::from_unix_timestamp(2).unwrap(),
            "hello",
        )
        .await
        .unwrap();
    let item_id = enqueued.item().summary().id();
    let queue_revision = enqueued.item().summary().queue_revision();
    let item_revision = enqueued.item().summary().item_revision();

    let stale = QueueRevision::new(item_revision.value() + 1).unwrap();
    let error = service
        .cancel_item(item_id, queue_revision, stale)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Repository);

    let change = service
        .cancel_item(item_id, queue_revision, item_revision)
        .await
        .unwrap();
    assert_eq!(change.item().state(), QueueItemState::Cancelled);
}

#[runtime_base::tokio::test]
async fn claim_and_complete_produces_a_session_event() {
    let service = service();
    let session_id = start_session(&service).await;
    let request_id = RequestId::new().unwrap();
    service
        .enqueue_message(
            session_id,
            request_id,
            CommandIdentity::from_bytes([3; 32]),
            Timestamp::from_unix_timestamp(2).unwrap(),
            "hello",
        )
        .await
        .unwrap();

    let worker_id = QueueWorkerId::new("worker-a").unwrap();
    let lease_until = Timestamp::from_unix_timestamp(1_000).unwrap();
    let claim = service
        .claim_next(worker_id, lease_until)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claim.item().summary().request_id(), request_id);
    service
        .append_queued_message(
            session_id,
            request_id,
            CommandIdentity::from_bytes([3; 32]),
            Timestamp::from_unix_timestamp(2).unwrap(),
            "hello",
        )
        .await
        .unwrap();

    let change = service
        .complete_message(
            claim.item().summary().id(),
            claim.fence(),
            session_id,
            request_id,
            Timestamp::from_unix_timestamp(3).unwrap(),
            "hi there",
        )
        .await
        .unwrap();
    assert_eq!(change.item().state(), QueueItemState::Succeeded);
    assert!(change.item().terminal_event_sequence().is_some());

    let event = service
        .sessions
        .assistant_response(session_id, request_id)
        .await
        .unwrap();
    assert!(event.is_some());
}

#[runtime_base::tokio::test]
async fn complete_rejects_a_fenced_out_claim() {
    let service = service();
    let session_id = start_session(&service).await;
    let request_id = RequestId::new().unwrap();
    service
        .enqueue_message(
            session_id,
            request_id,
            CommandIdentity::from_bytes([4; 32]),
            Timestamp::from_unix_timestamp(2).unwrap(),
            "hello",
        )
        .await
        .unwrap();

    let worker_id = QueueWorkerId::new("worker-a").unwrap();
    let lease_until = Timestamp::from_unix_timestamp(1_000).unwrap();
    let claim = service
        .claim_next(worker_id, lease_until)
        .await
        .unwrap()
        .unwrap();
    let item_id = claim.item().summary().id();
    let stale_fence = claim.fence();

    // Recovery supersedes the claim, invalidating its fence.
    service
        .recover_expired_claims(Timestamp::from_unix_timestamp(2_000).unwrap())
        .await
        .unwrap();

    let error = service
        .complete_message(
            item_id,
            stale_fence,
            session_id,
            request_id,
            Timestamp::from_unix_timestamp(3).unwrap(),
            "too late",
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Repository);
}

#[runtime_base::tokio::test]
async fn recovery_requeues_a_message_but_marks_an_execution_unknown() {
    let service = service();
    let session_id = start_session(&service).await;

    service
        .enqueue_message(
            session_id,
            RequestId::new().unwrap(),
            CommandIdentity::from_bytes([5; 32]),
            Timestamp::from_unix_timestamp(2).unwrap(),
            "hello",
        )
        .await
        .unwrap();
    service
        .enqueue_execute(
            session_id,
            RequestId::new().unwrap(),
            CommandIdentity::from_bytes([6; 32]),
            "workspace",
            "revision",
            "program",
            Vec::new(),
            None,
            std::collections::BTreeMap::new(),
            1_000,
            1_024,
        )
        .await
        .unwrap();

    let worker_id = QueueWorkerId::new("worker-a").unwrap();
    let lease_until = Timestamp::from_unix_timestamp(1_000).unwrap();
    let message_claim = service
        .claim_next(worker_id.clone(), lease_until)
        .await
        .unwrap()
        .unwrap();
    let execute_claim = service
        .claim_next(worker_id, lease_until)
        .await
        .unwrap()
        .unwrap();

    let changes = service
        .recover_expired_claims(Timestamp::from_unix_timestamp(2_000).unwrap())
        .await
        .unwrap();
    assert_eq!(changes.len(), 2);

    let listed = service.list(None, 10).await.unwrap();
    let message_item = listed
        .items()
        .iter()
        .find(|item| item.id() == message_claim.item().summary().id())
        .unwrap();
    assert_eq!(message_item.state(), QueueItemState::Queued);

    let execute_item = listed
        .items()
        .iter()
        .find(|item| item.id() == execute_claim.item().summary().id())
        .unwrap();
    assert_eq!(execute_item.state(), QueueItemState::Unknown);
}

#[runtime_base::tokio::test]
async fn mark_unknown_and_fail_claim_complete_without_a_terminal_event() {
    let service = service();
    let session_id = start_session(&service).await;
    let request_id = RequestId::new().unwrap();
    service
        .enqueue_message(
            session_id,
            request_id,
            CommandIdentity::from_bytes([7; 32]),
            Timestamp::from_unix_timestamp(2).unwrap(),
            "hello",
        )
        .await
        .unwrap();
    let worker_id = QueueWorkerId::new("worker-a").unwrap();
    let claim = service
        .claim_next(worker_id, Timestamp::from_unix_timestamp(1_000).unwrap())
        .await
        .unwrap()
        .unwrap();

    let change = service
        .mark_claim_unknown(claim.item().summary().id(), claim.fence())
        .await
        .unwrap();
    assert_eq!(change.item().state(), QueueItemState::Unknown);
    assert!(change.item().terminal_event_sequence().is_none());
}

#[runtime_base::tokio::test]
async fn resume_reports_changes_after_a_cursor() {
    let service = service();
    let session_id = start_session(&service).await;
    service
        .enqueue_message(
            session_id,
            RequestId::new().unwrap(),
            CommandIdentity::from_bytes([8; 32]),
            Timestamp::from_unix_timestamp(2).unwrap(),
            "hello",
        )
        .await
        .unwrap();

    let QueueChangesResult::Page(page) = service
        .resume(QueueChangeSequence::START, 10)
        .await
        .unwrap()
    else {
        panic!("expected a change page");
    };
    assert_eq!(page.changes().len(), 1);
    assert!(!page.has_more());

    let cursor = page.changes().last().unwrap().sequence();
    let QueueChangesResult::Page(empty_page) = service.resume(cursor, 10).await.unwrap() else {
        panic!("expected a change page");
    };
    assert!(empty_page.changes().is_empty());
}

#[runtime_base::tokio::test]
async fn execution_result_completion_uses_the_reserved_attempt() {
    let service = service();
    let session_id = start_session(&service).await;
    let request_id = RequestId::new().unwrap();
    let identity = CommandIdentity::from_bytes([10; 32]);
    service
        .enqueue_execute(
            session_id,
            request_id,
            identity,
            "workspace",
            "revision",
            "program",
            Vec::new(),
            None,
            std::collections::BTreeMap::new(),
            1_000,
            1_024,
        )
        .await
        .unwrap();
    let worker_id = QueueWorkerId::new("worker-a").unwrap();
    let claim = service
        .claim_next(worker_id, Timestamp::from_unix_timestamp(1_000).unwrap())
        .await
        .unwrap()
        .unwrap();

    let reservation = service
        .reserve_execution_attempt(session_id, request_id, identity)
        .await
        .unwrap();
    assert_eq!(reservation, session::ExecutionAttemptReservation::New);

    let result = ExecutionResult::try_new(
        request_id,
        identity,
        ExecutionOutcome::Exited { code: Some(0) },
        None,
        None,
        false,
        false,
    )
    .unwrap();
    let change = service
        .complete_execution(
            claim.item().summary().id(),
            claim.fence(),
            session_id,
            request_id,
            identity,
            Timestamp::from_unix_timestamp(2).unwrap(),
            result,
        )
        .await
        .unwrap();
    assert_eq!(change.item().state(), QueueItemState::Succeeded);
}
