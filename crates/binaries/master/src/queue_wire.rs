#![allow(
    unused_imports,
    reason = "MasterEndpoint comes from crate::connection::*, and Error/ErrorKind from a direct crate import"
)]
use crate::prelude::*;
use std::{
    collections::HashMap,
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use agent::{ChatRequest, ChatRole, ChatTurn};
use exec::{Cancellation, CommandExecutor, CommandRequest, RelativeDirectory};
use id_base::{RequestId, SessionId};
use master_services::MasterService;
use master_services::queue::QueueService;
use observe_base::tracing::warn;
use protocol::{Command, Frame, Message, ResumeQueueRequest};
use secure_channel::PeerIdentity;
use session::SessionRepository;
use time_base::Timestamp;
use worktree::{BranchName, OperationControl, WorktreeManager, WorktreeRequest};

use crate::config::*;
use crate::connection::*;
use crate::streaming::*;
use crate::{Error, ErrorKind};

/// A boxed future, matching the shape used by [`session::QueueRepository`]
/// without pulling in the `base` crate just for this one alias.
pub(crate) type BoxFuture<'a, T> =
    std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The error type every queue repository is erased to behind
/// [`DynQueueRepository`], so `MasterEndpoint<R>` can hold one queue backing
/// store without a second generic parameter. A newtype, not a bare
/// `Box<dyn Error>` alias, because [`session::QueueRepository::Error`]
/// itself must implement `std::error::Error`, which a boxed trait object
/// does not automatically satisfy.
#[derive(Debug)]
pub(crate) struct QueueRepositoryError(pub(crate) Box<dyn std::error::Error + Send + Sync>);

impl fmt::Display for QueueRepositoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for QueueRepositoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

/// A queue repository behind one shared trait object. Any
/// [`session::QueueRepository`] implementation can be erased to this type
/// (see the blanket `Arc<T>` impl in `tau-session`), so swapping the backing
/// store later does not change `MasterEndpoint<R>`'s field type.
pub(crate) type DynQueueRepository =
    dyn session::QueueRepository<Error = QueueRepositoryError> + Send + Sync;

/// Endpoint-owned outbound feeds for trusted queue collaborators. Each feed
/// has bounded buffering, so an unresponsive peer can never hold up durable
/// queue admission or the worker.
#[derive(Default)]
pub(crate) struct QueueSubscriberRegistry {
    next_id: AtomicU64,
    pub(crate) subscribers: Mutex<HashMap<u64, ::tokio::sync::mpsc::Sender<Message>>>,
}

impl QueueSubscriberRegistry {
    pub(crate) fn subscribe(&self) -> ::tokio::sync::mpsc::Receiver<Message> {
        let (sender, receiver) = ::tokio::sync::mpsc::channel(QUEUE_SUBSCRIBER_CAPACITY);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        match self.subscribers.lock() {
            Ok(mut subscribers) => {
                subscribers.insert(id, sender);
            }
            // A poisoned registry must not affect a committed queue change.
            // Retain its existing entries and admit this connection.
            Err(poisoned) => {
                poisoned.into_inner().insert(id, sender);
            }
        }
        receiver
    }

    pub(crate) async fn broadcast(&self, message: Message) {
        let subscribers: Vec<_> = match self.subscribers.lock() {
            Ok(subscribers) => subscribers
                .iter()
                .map(|(id, sender)| (*id, sender.clone()))
                .collect(),
            Err(poisoned) => poisoned
                .into_inner()
                .iter()
                .map(|(id, sender)| (*id, sender.clone()))
                .collect(),
        };
        let mut failed = Vec::new();
        for (id, sender) in subscribers {
            // Notifications are best-effort replicas of the durable queue
            // change feed. Never wait for a subscriber here: a full buffer is
            // handled by ResumeQueue reconciliation on the next request.
            if sender.try_send(message.clone()).is_err() {
                failed.push(id);
            }
        }
        if failed.is_empty() {
            return;
        }
        match self.subscribers.lock() {
            Ok(mut subscribers) => subscribers.retain(|id, _sender| !failed.contains(id)),
            Err(poisoned) => poisoned
                .into_inner()
                .retain(|id, _sender| !failed.contains(id)),
        }
    }
}

/// The error every [`InertQueueRepository`] operation returns.
#[derive(Debug)]
pub(crate) struct QueueRepositoryUnavailable;

impl fmt::Display for QueueRepositoryUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("queue repository is not yet configured")
    }
}

impl std::error::Error for QueueRepositoryUnavailable {}

/// Placeholder queue backing store: every operation fails. Nothing calls it
/// yet, since `handle_command` still rejects every queue command with "not
/// yet supported" (a later unit wires a durable repository and real
/// dispatch). It exists only so `MasterEndpoint<R>` has a `QueueService` to
/// construct and clone.
#[derive(Debug, Default)]
pub(crate) struct InertQueueRepository;

impl session::QueueRepository for InertQueueRepository {
    type Error = QueueRepositoryError;

    fn enqueue_or_load<'a>(
        &'a self,
        _key: session::IdempotencyKey,
        _request: session::QueueEnqueueRequest,
    ) -> BoxFuture<'a, Result<session::QueueEnqueueResult, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn list<'a>(
        &'a self,
        _after: Option<session::QueueItemId>,
        _page_items: usize,
    ) -> BoxFuture<'a, Result<session::QueueListPage, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn apply_edit<'a>(
        &'a self,
        _item_id: session::QueueItemId,
        _expected_queue_revision: session::QueueRevision,
        _expected_item_revision: session::QueueRevision,
        _operation: session::QueueEditOperation,
    ) -> BoxFuture<'a, Result<session::QueueChange, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn load_detail<'a>(
        &'a self,
        _item_id: session::QueueItemId,
    ) -> BoxFuture<'a, Result<Option<session::QueueItemDetail>, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn acquire_worker<'a>(
        &'a self,
        _worker_id: session::QueueWorkerId,
        _lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<session::QueueWorkerLease>, Self::Error>> {
        Box::pin(async { Ok(None) })
    }

    fn peek_worker_lease<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<Option<session::QueueWorkerLease>, Self::Error>> {
        Box::pin(async { Ok(None) })
    }

    fn release_worker<'a>(
        &'a self,
        _lease: session::QueueWorkerLease,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(async { Ok(()) })
    }

    fn claim_next<'a>(
        &'a self,
        _worker_id: session::QueueWorkerId,
        _lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<session::QueueClaim>, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn complete_claim<'a>(
        &'a self,
        _item_id: session::QueueItemId,
        _fence: session::QueueLeaseFence,
        _outcome: session::QueueCompletionOutcome,
    ) -> BoxFuture<'a, Result<session::QueueChange, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn recover_expired_claims<'a>(
        &'a self,
        _now: Timestamp,
    ) -> BoxFuture<'a, Result<Vec<session::QueueChange>, Self::Error>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn changes_after<'a>(
        &'a self,
        _after: session::QueueChangeSequence,
        _page_items: usize,
    ) -> BoxFuture<'a, Result<session::QueueChangesResult, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }
}

/// Wraps [`InertQueueRepository`] behind [`DynQueueRepository`] for every
/// endpoint constructed via [`MasterEndpoint::bare`], until a later unit
/// threads a durable repository through construction instead.
pub(crate) fn inert_queue_service<R>(
    sessions: MasterService<R>,
) -> QueueService<Arc<DynQueueRepository>, R> {
    let repository: Arc<DynQueueRepository> = Arc::new(InertQueueRepository);
    QueueService::new(repository, sessions)
}

/// Adapts any [`session::QueueRepository`] implementation to the shared
/// [`QueueRepositoryError`] used by [`DynQueueRepository`], so a concrete
/// repository (e.g. the same SQLite repository backing `MasterEndpoint<R>`'s
/// session service) can back the queue field without changing its type.
pub(crate) struct ErasedQueueRepository<Q>(pub(crate) Q);

impl<Q> session::QueueRepository for ErasedQueueRepository<Q>
where
    Q: session::QueueRepository,
    Q::Error: std::error::Error + Send + Sync + 'static,
{
    type Error = QueueRepositoryError;

    fn enqueue_or_load<'a>(
        &'a self,
        key: session::IdempotencyKey,
        request: session::QueueEnqueueRequest,
    ) -> BoxFuture<'a, Result<session::QueueEnqueueResult, Self::Error>> {
        Box::pin(async move {
            self.0
                .enqueue_or_load(key, request)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn list<'a>(
        &'a self,
        after: Option<session::QueueItemId>,
        page_items: usize,
    ) -> BoxFuture<'a, Result<session::QueueListPage, Self::Error>> {
        Box::pin(async move {
            self.0
                .list(after, page_items)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn apply_edit<'a>(
        &'a self,
        item_id: session::QueueItemId,
        expected_queue_revision: session::QueueRevision,
        expected_item_revision: session::QueueRevision,
        operation: session::QueueEditOperation,
    ) -> BoxFuture<'a, Result<session::QueueChange, Self::Error>> {
        Box::pin(async move {
            self.0
                .apply_edit(
                    item_id,
                    expected_queue_revision,
                    expected_item_revision,
                    operation,
                )
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn load_detail<'a>(
        &'a self,
        item_id: session::QueueItemId,
    ) -> BoxFuture<'a, Result<Option<session::QueueItemDetail>, Self::Error>> {
        Box::pin(async move {
            self.0
                .load_detail(item_id)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn acquire_worker<'a>(
        &'a self,
        worker_id: session::QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<session::QueueWorkerLease>, Self::Error>> {
        Box::pin(async move {
            self.0
                .acquire_worker(worker_id, lease_until)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn peek_worker_lease<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<Option<session::QueueWorkerLease>, Self::Error>> {
        Box::pin(async move {
            self.0
                .peek_worker_lease()
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn release_worker<'a>(
        &'a self,
        lease: session::QueueWorkerLease,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(async move {
            self.0
                .release_worker(lease)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn claim_next<'a>(
        &'a self,
        worker_id: session::QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<session::QueueClaim>, Self::Error>> {
        Box::pin(async move {
            self.0
                .claim_next(worker_id, lease_until)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn complete_claim<'a>(
        &'a self,
        item_id: session::QueueItemId,
        fence: session::QueueLeaseFence,
        outcome: session::QueueCompletionOutcome,
    ) -> BoxFuture<'a, Result<session::QueueChange, Self::Error>> {
        Box::pin(async move {
            self.0
                .complete_claim(item_id, fence, outcome)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn recover_expired_claims<'a>(
        &'a self,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<Vec<session::QueueChange>, Self::Error>> {
        Box::pin(async move {
            self.0
                .recover_expired_claims(now)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn changes_after<'a>(
        &'a self,
        after: session::QueueChangeSequence,
        page_items: usize,
    ) -> BoxFuture<'a, Result<session::QueueChangesResult, Self::Error>> {
        Box::pin(async move {
            self.0
                .changes_after(after, page_items)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }
}
/// Computes a lease deadline `duration` from now.
fn queue_lease_deadline(duration: Duration) -> Result<Timestamp, Error> {
    Timestamp::from_unix_timestamp(
        Timestamp::now_utc()
            .unix_timestamp()
            .saturating_add(duration.as_secs() as i64),
    )
    .map_err(|error| master_err!(Lifecycle, "queue worker lease is invalid", error))
}

impl<R> MasterEndpoint<R>
where
    R: SessionRepository + Send + Sync + 'static,
{
    /// Registers one paired peer for unsolicited queue changes. Trust-only,
    /// same as the queue mutation commands: any paired peer observes every
    /// other peer's queue activity, by design.
    pub(crate) fn subscribe_queue_changes(
        &self,
        peer: &PeerIdentity,
    ) -> Result<::tokio::sync::mpsc::Receiver<Message>, Error> {
        self.security.require_trusted(peer)?;
        Ok(self.queue_subscribers.subscribe())
    }

    /// Queues an unsolicited durable change for every currently connected
    /// trusted collaborator. Delivery failure is intentionally best-effort:
    /// `ResumeQueue` is the authoritative recovery path.
    pub(crate) async fn broadcast_queue_change(&self, change: &session::QueueChange) {
        self.queue_subscribers
            .broadcast(Message::QueueChanged(protocol::QueueChangedResponse {
                request_id: None,
                sequence: change.sequence().value(),
                item: to_wire_queue_item_summary(change.item()),
            }))
            .await;
    }

    /// Broadcasts a just-committed summary when an older port returns the
    /// item but not its feed row. Queue revisions and change sequences are
    /// advanced together by the sole SQLite queue writer (revision begins at
    /// one and the feed begins at zero), preserving the wire cursor.
    pub(crate) async fn broadcast_queue_summary(&self, summary: &session::QueueItemSummary) {
        let sequence =
            session::QueueChangeSequence::new(summary.queue_revision().value().saturating_sub(1));
        self.queue_subscribers
            .broadcast(Message::QueueChanged(protocol::QueueChangedResponse {
                request_id: None,
                sequence: sequence.value(),
                item: to_wire_queue_item_summary(summary),
            }))
            .await;
    }

    /// Runs the single durable queue worker until endpoint shutdown.
    ///
    /// Recovery is performed before the first claim. Each claim is fenced and
    /// leases for a finite interval; shutdown stops new claims and leaves an
    /// in-flight item running for the repository's explicit recovery policy.
    pub(crate) async fn run_queue_worker(
        &self,
        mut shutdown: ::tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), Error> {
        if !self.queue_enabled {
            return Ok(());
        }
        let worker_id = session::QueueWorkerId::new(format!(
            "master-{}",
            id_base::Id::new_v4().map_err(|error| master_err!(
                Entropy,
                "failed to create queue worker id",
                error
            ))?
        ))
        .map_err(|error| master_err!(Lifecycle, "queue worker id is invalid", error))?;
        // Peeked only for the reclaim log below: a stale lease is retaken
        // automatically by `acquire_worker`'s own query, not by this read.
        let previous_lease = self.queue.peek_worker_lease().await.ok().flatten();
        let worker_lease_until = queue_lease_deadline(QUEUE_WORKER_HEARTBEAT_LEASE)?;
        let Some(worker_lease) = self
            .queue
            .acquire_worker(worker_id.clone(), worker_lease_until)
            .await
            .map_err(|error| {
                master_err!(Service, "master could not acquire queue worker", error)
            })?
        else {
            return Err(master_err!(
                Lifecycle,
                "another master owns the queue worker"
            ));
        };
        if let Some(previous) = previous_lease
            && previous.worker_id() != &worker_id
        {
            let staleness = Timestamp::now_utc()
                .unix_timestamp()
                .saturating_sub(previous.lease_until().unix_timestamp());
            warn!(
                previous_worker = previous.worker_id().as_str(),
                staleness_seconds = staleness,
                "reclaiming an abandoned queue worker lease"
            );
        }
        let result = async {
            loop {
                if *shutdown.borrow() {
                    return Ok(());
                }
                // Renewing on every polling turn keeps ownership fresh while the
                // worker is idle. This lease is intentionally short (see
                // `QUEUE_WORKER_HEARTBEAT_LEASE`); item execution below renews it
                // separately with its own concurrent heartbeat.
                let renewal_until = queue_lease_deadline(QUEUE_WORKER_HEARTBEAT_LEASE)?;
                if self
                    .queue
                    .acquire_worker(worker_id.clone(), renewal_until)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not renew queue worker", error)
                    })?
                    .is_none()
                {
                    return Err(master_err!(Lifecycle, "queue worker lease was lost"));
                }
                let now = Timestamp::now_utc();
                // Recovery must be revisited after startup as leases can expire
                // while the worker is idle (including when a prior master was
                // still shutting down). A one-shot startup pass can otherwise
                // strand the queue until a second restart.
                let recovered = self
                    .queue
                    .recover_expired_claims(now)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not recover queue claims", error)
                    })?;
                if !recovered.is_empty() {
                    for change in &recovered {
                        self.broadcast_queue_change(change).await;
                    }
                    self.queue_notify.notify_one();
                }
                let lease_until = queue_lease_deadline(QUEUE_ITEM_CLAIM_LEASE)?;
                let claim = self
                    .queue
                    .claim_next(worker_id.clone(), lease_until)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not claim queue work", error)
                    })?;
                let Some(claim) = claim else {
                    ::tokio::select! {
                        _ = self.queue_notify.notified() => {},
                        _ = ::tokio::time::sleep(QUEUE_WORKER_POLL_INTERVAL) => {},
                        _ = shutdown.changed() => return Ok(()),
                    }
                    continue;
                };
                self.broadcast_queue_summary(claim.item().summary()).await;
                let execute_result = self
                    .execute_queue_claim_with_heartbeat(&claim, &mut shutdown, &worker_id)
                    .await?;
                if let Err(error) = execute_result {
                    warn!(item = %claim.item().summary().id(), error = %error.message(), "queue worker could not execute claimed item");
                    // A model or process failure can follow an external effect;
                    // prefer the conservative terminal state over an automatic rerun.
                    let completion = self
                        .queue
                        .mark_claim_unknown(claim.item().summary().id(), claim.fence())
                        .await;
                    match completion {
                        Ok(change) => self.broadcast_queue_change(&change).await,
                        Err(completion_error) => {
                            return Err(master_err!(
                                Service,
                                "master could not resolve failed queue claim",
                                completion_error
                            ));
                        }
                    }
                }
                self.queue_notify.notify_one();
            }
        };
        let result = result.await;
        self.queue
            .release_worker(worker_lease)
            .await
            .map_err(|error| {
                master_err!(Service, "master could not release queue worker", error)
            })?;
        result
    }

    /// Runs [`Self::execute_queue_claim`] while renewing the worker-ownership
    /// lease on a fixed cadence, so a long execution does not let its own
    /// short heartbeat lease ([`QUEUE_WORKER_HEARTBEAT_LEASE`]) go stale and
    /// get reclaimed out from under it. The item's own claim lease
    /// ([`QUEUE_ITEM_CLAIM_LEASE`]) is unaffected and already covers the
    /// worst case on its own.
    ///
    /// Returns `Err` only for a fatal heartbeat failure (lease lost); the
    /// execution's own outcome is the nested `Result`.
    async fn execute_queue_claim_with_heartbeat(
        &self,
        claim: &session::QueueClaim,
        shutdown: &mut ::tokio::sync::watch::Receiver<bool>,
        worker_id: &session::QueueWorkerId,
    ) -> Result<Result<(), Error>, Error> {
        let mut heartbeat = ::tokio::time::interval_at(
            ::tokio::time::Instant::now() + QUEUE_WORKER_HEARTBEAT_INTERVAL,
            QUEUE_WORKER_HEARTBEAT_INTERVAL,
        );
        let execute_future = self.execute_queue_claim(claim, shutdown);
        ::tokio::pin!(execute_future);
        loop {
            ::tokio::select! {
                result = &mut execute_future => return Ok(result),
                _ = heartbeat.tick() => {
                    let renewal_until = queue_lease_deadline(QUEUE_WORKER_HEARTBEAT_LEASE)?;
                    if self
                        .queue
                        .acquire_worker(worker_id.clone(), renewal_until)
                        .await
                        .map_err(|error| {
                            master_err!(Service, "master could not renew queue worker", error)
                        })?
                        .is_none()
                    {
                        return Err(master_err!(Lifecycle, "queue worker lease was lost"));
                    }
                }
            }
        }
    }

    pub(crate) async fn execute_queue_claim(
        &self,
        claim: &session::QueueClaim,
        shutdown: &mut ::tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), Error> {
        let summary = claim.item().summary();
        match claim.item().payload() {
            session::QueueItemPayload::Message { content } => {
                let command_identity = Command::EnqueueMessage {
                    request_id: summary.request_id().into_uuid(),
                    session_id: summary.session_id().into_uuid(),
                    content: content.clone(),
                }
                .identity();
                self.queue
                    .append_queued_message(
                        summary.session_id(),
                        summary.request_id(),
                        command_identity,
                        Timestamp::now_utc(),
                        content.clone(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not append queued message", error)
                    })?;
                let snapshot =
                    self.service
                        .session(summary.session_id())
                        .await
                        .map_err(|error| {
                            master_err!(
                                Service,
                                "master could not load queued message session",
                                error
                            )
                        })?;
                let provider = {
                    let profiles = self.model_profiles.read().map_err(|_error| {
                        master_err!(Lifecycle, "model profile registry lock is poisoned")
                    })?;
                    let profile = snapshot
                        .model_profile()
                        .unwrap_or(profiles.default_profile.as_str());
                    profiles.provider(profile).cloned().ok_or_else(|| {
                        master_err!(
                            Unavailable,
                            "no model profile is configured; use AddModelProfile or AddOpenRouterModelProfile first"
                        )
                    })?
                };
                let history = self
                    .queued_message_history(summary.session_id(), snapshot.last_sequence())
                    .await?;
                let request = ChatRequest::try_new(summary.request_id(), history, content.clone())
                    .map_err(|error| {
                        master_err!(Model, "queued model request is invalid", error)
                    })?;
                let generation = self.complete_with_tools(
                    provider.as_ref(),
                    summary.request_id(),
                    summary.session_id().into(),
                    request,
                );
                tokio::pin!(generation);
                let (response, _usage) = ::tokio::select! {
                    result = ::tokio::time::timeout(self.config.model_timeout(), &mut generation) => result
                        .map_err(|error| master_err!(Model, "queued model completion timed out", error))??,
                    _ = shutdown.changed() => {
                        // Mirror the per-connection handler's graceful cancel: give
                        // an in-flight tool a bounded window to unwind instead of
                        // dropping `generation` (and its worktree/process state)
                        // outright.
                        if self.cancel_active_tool()? {
                            match ::tokio::time::timeout(TOOL_CANCELLATION_CLEANUP_TIMEOUT, &mut generation)
                                .await
                            {
                                Ok(Ok(_response)) => {}
                                Ok(Err(error)) if is_expected_execution_cancellation(&error) => {}
                                Ok(Err(error)) => return Err(error),
                                Err(error) => {
                                    return Err(master_err!(
                                        Lifecycle,
                                        "queue worker tool cleanup timed out during shutdown",
                                        error,
                                    ));
                                }
                            }
                        }
                        return Err(master_err!(
                            Lifecycle,
                            "queue worker stopped during message generation"
                        ));
                    }
                };
                let change = self
                    .queue
                    .complete_message(
                        summary.id(),
                        claim.fence(),
                        summary.session_id(),
                        summary.request_id(),
                        Timestamp::now_utc(),
                        response,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not complete queued message", error)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(())
            }
            session::QueueItemPayload::CreateCheckpoint { label } => {
                let identity = Command::CreateCheckpoint {
                    request_id: summary.request_id().into_uuid(),
                    session_id: summary.session_id().into_uuid(),
                    label: label.clone(),
                }
                .identity();
                let change = self
                    .queue
                    .complete_checkpoint(
                        summary.id(),
                        claim.fence(),
                        summary.session_id(),
                        summary.request_id(),
                        identity,
                        Timestamp::now_utc(),
                        label.clone(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(
                            Service,
                            "master could not complete queued checkpoint",
                            error
                        )
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(())
            }
            session::QueueItemPayload::CompleteSession => {
                let identity = Command::CompleteSession {
                    request_id: summary.request_id().into_uuid(),
                    session_id: summary.session_id().into_uuid(),
                }
                .identity();
                let change = self
                    .queue
                    .complete_session(
                        summary.id(),
                        claim.fence(),
                        summary.session_id(),
                        summary.request_id(),
                        identity,
                        Timestamp::now_utc(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not complete queued session", error)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(())
            }
            session::QueueItemPayload::SelectModelProfile { profile } => {
                let identity = Command::SelectModelProfile {
                    request_id: summary.request_id().into_uuid(),
                    session_id: summary.session_id().into_uuid(),
                    profile: profile.clone(),
                }
                .identity();
                let change = self
                    .queue
                    .complete_model_profile(
                        summary.id(),
                        claim.fence(),
                        summary.session_id(),
                        summary.request_id(),
                        identity,
                        Timestamp::now_utc(),
                        profile.clone(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(
                            Service,
                            "master could not complete queued model selection",
                            error
                        )
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(())
            }
            session::QueueItemPayload::Execute(payload) => {
                self.execute_queued_execution(claim, payload).await
            }
        }
    }

    /// Loads the bounded conversational prefix for a queued message. The
    /// command's own persisted user event is the current session tail when a
    /// FIFO claim begins, so it is excluded: it remains the request content,
    /// not duplicated as a history turn.
    async fn queued_message_history(
        &self,
        session_id: SessionId,
        last_sequence: u64,
    ) -> Result<Vec<ChatTurn>, Error> {
        let history_start = last_sequence
            .saturating_sub(HISTORY_WINDOW_EVENTS as u64)
            .max(1);
        if history_start >= last_sequence {
            return Ok(Vec::new());
        }
        let page = self
            .service
            .event_page(
                session_id,
                history_start,
                (last_sequence - history_start) as usize,
            )
            .await
            .map_err(|error| {
                master_err!(Service, "master could not load queued chat history", error)
            })?;
        Ok(page
            .events()
            .iter()
            .filter_map(|event| match event.payload() {
                event_log::EventPayload::Message { content } => {
                    ChatTurn::try_new(ChatRole::User, content.clone()).ok()
                }
                event_log::EventPayload::AssistantResponse(response) => {
                    ChatTurn::try_new(ChatRole::Assistant, response.content()).ok()
                }
                _ => None,
            })
            .collect())
    }

    /// Executes a previously claimed argv payload. The execution-attempt
    /// reservation is acquired before creating a worktree or process, so an
    /// expired/recovered direct execution can never be silently launched
    /// twice.
    async fn execute_queued_execution(
        &self,
        claim: &session::QueueClaim,
        payload: &session::QueueExecutePayload,
    ) -> Result<(), Error> {
        let summary = claim.item().summary();
        let runtime = self
            .execution
            .as_ref()
            .ok_or_else(|| master_err!(Unavailable, "local execution is not configured"))?;
        if payload.workspace() != runtime.workspace.as_str() {
            return Err(master_err!(
                Protocol,
                "execution workspace is not available"
            ));
        }
        let request_id = summary.request_id().into_uuid();
        let session_id = summary.session_id().into_uuid();
        let identity = Command::EnqueueExecute {
            request_id,
            session_id,
            workspace: payload.workspace().to_owned(),
            revision: payload.revision().to_owned(),
            program: payload.program().to_owned(),
            arguments: payload.arguments().to_vec(),
            directory: payload.directory().map(ToOwned::to_owned),
            environment: payload.environment().clone(),
            timeout_ms: payload.timeout_ms(),
            output_limit: payload.output_limit(),
        }
        .identity();
        match self
            .queue
            .reserve_execution_attempt(summary.session_id(), summary.request_id(), identity)
            .await
            .map_err(|error| {
                master_err!(Service, "master could not reserve queued execution", error)
            })? {
            session::ExecutionAttemptReservation::New => {}
            session::ExecutionAttemptReservation::Existing => {
                return Err(master_err!(
                    Lifecycle,
                    "queued execution outcome is uncertain because a prior attempt may have run"
                ));
            }
        }
        let mut command = CommandRequest::new(
            payload.program().to_owned(),
            payload
                .arguments()
                .iter()
                .cloned()
                .map(Into::into)
                .collect(),
            Duration::from_millis(payload.timeout_ms()),
            payload.output_limit(),
        )
        .map_err(|error| master_err!(Protocol, "queued execution command is invalid", error))?;
        if let Some(directory) = payload.directory() {
            command =
                command.with_directory(RelativeDirectory::new(directory.to_owned()).map_err(
                    |error| master_err!(Protocol, "queued execution directory is invalid", error),
                )?);
        }
        for (key, value) in payload.environment() {
            command = command
                .with_environment(key.clone(), value.clone())
                .map_err(|error| {
                    master_err!(Protocol, "queued execution environment is invalid", error)
                })?;
        }
        let branch = BranchName::new(format!("tau/execute/{request_id}"))
            .map_err(|error| master_err!(Protocol, "queued execution branch is invalid", error))?;
        let worktree_request = WorktreeRequest::new(
            runtime.repository.clone(),
            runtime.worktree_root.join(request_id.to_string()),
            branch,
            payload.revision().to_owned(),
        )
        .map_err(|error| {
            master_err!(
                Protocol,
                "queued execution worktree request is invalid",
                error
            )
        })?;
        let control = OperationControl::new(Duration::from_millis(payload.timeout_ms())).map_err(
            |error| master_err!(Protocol, "queued execution deadline is invalid", error),
        )?;
        let cancellation = Cancellation::default();
        let _active_execution = runtime.install_execution_cancellation(
            format!("queue-execute/{request_id}"),
            cancellation.clone(),
        )?;
        let worktree = runtime
            .worktrees
            .create(worktree_request, control)
            .await
            .map_err(|error| {
                master_err!(Service, "queued execution worktree creation failed", error)
            })?;
        let result = with_worktree(runtime, worktree, async |worktree| {
            let command_result = runtime
                .executor
                .execute(worktree.path(), command, cancellation)
                .await
                .map_err(|error| master_err!(Service, "queued local execution failed", error))?;
            let stdout_artifact = store_execution_output(
                &runtime.blobs,
                command_result.stdout(),
                payload.output_limit(),
            )
            .await?;
            let stderr_artifact = store_execution_output(
                &runtime.blobs,
                command_result.stderr(),
                payload.output_limit(),
            )
            .await?;
            execution_event_result(
                summary.request_id(),
                identity,
                &command_result,
                stdout_artifact,
                stderr_artifact,
            )
        })
        .await?;
        let change = self
            .queue
            .complete_execution(
                summary.id(),
                claim.fence(),
                summary.session_id(),
                summary.request_id(),
                identity,
                Timestamp::now_utc(),
                result,
            )
            .await
            .map_err(|error| {
                master_err!(Service, "master could not complete queued execution", error)
            })?;
        self.broadcast_queue_change(&change).await;
        Ok(())
    }

    /// Accepts a message into the durable queue without waiting for model
    /// generation. The worker owns the later provider call.
    pub(crate) async fn enqueue_message(
        &self,
        request_id: id_base::Id,
        session_id: id_base::Id,
        content: String,
        identity: id_base::CommandIdentity,
    ) -> Result<Frame, Error> {
        let accepted = self
            .queue
            .enqueue_message(
                SessionId::from_uuid(session_id),
                RequestId::from_uuid(request_id),
                identity,
                Timestamp::now_utc(),
                content,
            )
            .await
            .map_err(|error| master_err!(Service, "master could not enqueue message", error))?;
        if !accepted.replayed() {
            self.broadcast_queue_summary(accepted.item().summary())
                .await;
        }
        self.queue_notify.notify_one();
        Ok(queue_accepted_frame(request_id, &accepted))
    }

    pub(crate) async fn handle_resume_queue(
        &self,
        request: ResumeQueueRequest,
    ) -> Result<Frame, Error> {
        let after = session::QueueChangeSequence::new(request.after);
        let page_items = usize::try_from(request.page_items)
            .map_err(|error| master_err!(Protocol, "resume queue page size is invalid", error,))?;
        let result = self
            .queue
            .resume(after, page_items)
            .await
            .map_err(|error| master_err!(Service, "master could not resume the queue", error,))?;
        let response = match result {
            session::QueueChangesResult::Page(page) => {
                let changes: Vec<_> = page.changes().iter().map(to_wire_queue_change).collect();
                let cursor = changes
                    .last()
                    .map_or(request.after, |change| change.sequence);
                protocol::QueueSyncResponse {
                    request_id: request.request_id,
                    changes,
                    cursor,
                    has_more: page.has_more(),
                    snapshot_required: false,
                }
            }
            session::QueueChangesResult::SnapshotRequired => protocol::QueueSyncResponse {
                request_id: request.request_id,
                changes: Vec::new(),
                cursor: 0,
                has_more: false,
                snapshot_required: true,
            },
        };
        Ok(Frame::new(Message::QueueSync(response)))
    }
}
pub(crate) fn queue_revision_from_wire(value: u64) -> Result<session::QueueRevision, Error> {
    session::QueueRevision::new(value)
        .map_err(|error| master_err!(Protocol, "queue revision is invalid", error,))
}

pub(crate) fn queue_move_anchor_from_wire(
    anchor: protocol::WireQueueMoveAnchor,
) -> session::QueueMoveAnchor {
    match anchor {
        protocol::WireQueueMoveAnchor::Head => session::QueueMoveAnchor::Head,
        protocol::WireQueueMoveAnchor::Tail => session::QueueMoveAnchor::Tail,
        protocol::WireQueueMoveAnchor::Before { item_id } => {
            session::QueueMoveAnchor::Before(session::QueueItemId::from_uuid(item_id))
        }
        protocol::WireQueueMoveAnchor::After { item_id } => {
            session::QueueMoveAnchor::After(session::QueueItemId::from_uuid(item_id))
        }
    }
}

pub(crate) fn queue_payload_from_wire(
    payload: protocol::WireQueueItemPayload,
) -> Result<session::QueueItemPayload, Error> {
    match payload {
        protocol::WireQueueItemPayload::Message { content } => {
            session::QueueItemPayload::message(content)
                .map_err(|error| master_err!(Protocol, "queue message payload is invalid", error,))
        }
        protocol::WireQueueItemPayload::CreateCheckpoint { label } => {
            session::QueueItemPayload::create_checkpoint(label).map_err(|error| {
                master_err!(Protocol, "queue checkpoint payload is invalid", error,)
            })
        }
        protocol::WireQueueItemPayload::CompleteSession => {
            Ok(session::QueueItemPayload::complete_session())
        }
        protocol::WireQueueItemPayload::SelectModelProfile { profile } => {
            session::QueueItemPayload::select_model_profile(profile)
                .map_err(|error| master_err!(Protocol, "queue profile payload is invalid", error,))
        }
        protocol::WireQueueItemPayload::Execute {
            workspace,
            revision,
            program,
            arguments,
            directory,
            environment,
            timeout_ms,
            output_limit,
        } => session::QueueExecutePayload::try_new(
            workspace,
            revision,
            program,
            arguments,
            directory,
            environment,
            timeout_ms,
            output_limit,
        )
        .map(session::QueueItemPayload::Execute)
        .map_err(|error| master_err!(Protocol, "queue execute payload is invalid", error,)),
    }
}

pub(crate) fn to_wire_queue_item_kind(kind: session::QueueItemKind) -> protocol::WireQueueItemKind {
    match kind {
        session::QueueItemKind::Message => protocol::WireQueueItemKind::Message,
        session::QueueItemKind::Execute => protocol::WireQueueItemKind::Execute,
        session::QueueItemKind::CreateCheckpoint => protocol::WireQueueItemKind::CreateCheckpoint,
        session::QueueItemKind::CompleteSession => protocol::WireQueueItemKind::CompleteSession,
        session::QueueItemKind::SelectModelProfile => {
            protocol::WireQueueItemKind::SelectModelProfile
        }
    }
}

pub(crate) fn to_wire_queue_item_state(
    state: session::QueueItemState,
) -> protocol::WireQueueItemState {
    match state {
        session::QueueItemState::Queued => protocol::WireQueueItemState::Queued,
        session::QueueItemState::Running => protocol::WireQueueItemState::Running,
        session::QueueItemState::Succeeded => protocol::WireQueueItemState::Succeeded,
        session::QueueItemState::Failed => protocol::WireQueueItemState::Failed,
        session::QueueItemState::Cancelled => protocol::WireQueueItemState::Cancelled,
        session::QueueItemState::Unknown => protocol::WireQueueItemState::Unknown,
    }
}

pub(crate) fn to_wire_queue_item_summary(
    summary: &session::QueueItemSummary,
) -> protocol::WireQueueItemSummary {
    protocol::WireQueueItemSummary {
        item_id: summary.id().into_uuid(),
        session_id: summary.session_id().into(),
        request_id: summary.request_id().into(),
        kind: to_wire_queue_item_kind(summary.kind()),
        state: to_wire_queue_item_state(summary.state()),
        position: summary.position().value(),
        item_revision: summary.item_revision().value(),
        queue_revision: summary.queue_revision().value(),
        created_at: protocol::WireTimestamp::from_timestamp(summary.created_at()),
        updated_at: protocol::WireTimestamp::from_timestamp(summary.updated_at()),
        terminal_event_sequence: summary.terminal_event_sequence(),
    }
}

pub(crate) fn to_wire_queue_change(change: &session::QueueChange) -> protocol::WireQueueChange {
    protocol::WireQueueChange {
        sequence: change.sequence().value(),
        item: to_wire_queue_item_summary(change.item()),
    }
}

pub(crate) fn queue_changed_frame(
    request_id: Option<id_base::Id>,
    change: &session::QueueChange,
) -> Frame {
    Frame::new(Message::QueueChanged(protocol::QueueChangedResponse {
        request_id,
        sequence: change.sequence().value(),
        item: to_wire_queue_item_summary(change.item()),
    }))
}

pub(crate) fn queue_accepted_frame(
    request_id: id_base::Id,
    accepted: &session::QueueEnqueueResult,
) -> Frame {
    Frame::new(Message::QueueAccepted(protocol::QueueAcceptedResponse {
        request_id: Some(request_id),
        item: to_wire_queue_item_summary(accepted.item().summary()),
        replayed: accepted.replayed(),
    }))
}
