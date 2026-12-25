//! [`SessionHandle`]: the actor's API in domain terms, for master-runtime.
use crate::prelude::*;

use std::{fmt, sync::Arc};

use session::re_exports::{BlobRef, IdempotencyKey, ItemId, SessionId};
use tokio::sync::{
    mpsc::{self, error::TrySendError},
    oneshot,
};
use work_queue::{Actor, EnqueueCommand, StateKind, StopScope, Title, WorkItem};

use crate::{
    ContextMeter, Inbox, IndexWatch, StatusWatch, SubscribeRequest, Subscription,
    context_usage::{OpenQuestion, UsageTarget},
};

pub use approval::{ApprovalResponded, RespondApprovalRequest};
pub use blobs::{BlobsCollected, CollectBlobsRequest};
pub use choice::{RespondSummaryChoiceRequest, SummaryChoiceResponded};
pub use proposal::{PlanOutcome, PlanRefusal, PlanResponded, RespondPlanRequest};
pub use queue::{EditRequest, Edited, RetryRequest};

mod approval;
mod blobs;
mod choice;
mod proposal;
mod queue;
mod usage;

/// Enqueue a work item (work inbox).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnqueueRequest {
    /// The validated command.
    pub command: EnqueueCommand,
    /// Who submits it; set by the endpoint from the connection, never from a body.
    pub by: Actor,
    /// The submitter's idempotency key.
    pub key: IdempotencyKey,
    /// The submitter's finished uploads the payload may adopt (S3-3 §7.3): the endpoint
    /// vouches that each was staged by `by` in this session and published by digest.
    pub uploads: Vec<BlobRef>,
}

/// An accepted enqueue: the item is durably queued.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Enqueued {
    /// The item as committed, or as it is now for a replay.
    pub item: WorkItem,
    /// The queue feed position of the enqueue; `0` for a replay.
    pub queue_change_seq: u64,
    /// The key was seen before with the same command.
    pub replayed: bool,
}

/// Stop running or queued items (control inbox).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StopRequest {
    /// What to stop.
    pub scope: StopScope,
    /// Who stops.
    pub by: Actor,
    /// The idempotency key.
    pub key: IdempotencyKey,
}

/// One stop target and its state after the Stop committed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StopTargetState {
    /// The item.
    pub item: ItemId,
    /// `stopping`, `cancelled`, or a terminal state for a no-op.
    pub state: StateKind,
}

/// An accepted Stop. The durable outcome follows as events.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StopAccepted {
    /// The control-lane Stop record.
    pub stop_item: ItemId,
    /// The targets.
    pub targets: Vec<StopTargetState>,
    /// The key was seen before with the same command.
    pub replayed: bool,
}

/// Rename the session (control inbox).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetTitleRequest {
    /// The new title.
    pub title: Title,
    /// Who renames.
    pub by: Actor,
    /// The idempotency key.
    pub key: IdempotencyKey,
}

/// An accepted rename.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TitleAccepted {
    /// The control-lane record.
    pub item: ItemId,
    /// The key was seen before with the same command.
    pub replayed: bool,
}

pub(crate) type Reply<T> = oneshot::Sender<Result<T, Error>>;

/// Control inbox messages: applied before any work.
#[derive(Debug)]
pub(crate) enum Control {
    Stop(StopRequest, Reply<StopAccepted>),
    SetTitle(SetTitleRequest, Reply<TitleAccepted>),
    Subscribe(SubscribeRequest, Reply<Subscription>),
    RespondApproval(Box<RespondApprovalRequest>, Reply<ApprovalResponded>),
    RespondPlan(Box<RespondPlanRequest>, Reply<PlanResponded>),
    RespondSummaryChoice(RespondSummaryChoiceRequest, Reply<SummaryChoiceResponded>),
    /// The question, answered at once; the asker estimates.
    ReadSummaryChoice(session::re_exports::SummaryChoiceId, Reply<OpenQuestion>),
    ReadApproval(
        session::re_exports::ApprovalId,
        Reply<Option<session::ApprovalRecord>>,
    ),
    /// What to measure, answered at once; the asker measures.
    ContextUsage(Reply<(Arc<ContextMeter>, UsageTarget)>),
    /// A profile changed.
    ProfilesChanged,
    OpenScript(Reply<Option<session::re_exports::ToolCallId>>),
    Edit(Box<EditRequest>, Reply<Edited>),
    SubscribeQueue(
        crate::QueueSubscribeRequest,
        Reply<crate::QueueSubscription>,
    ),
    ListQueue(u16, Reply<session::QueueSnapshot>),
    ReadItem(ItemId, Reply<WorkItem>),
    ReadHistory(ItemId, u16, Reply<work_queue::ItemHistory>),
    CollectBlobs(CollectBlobsRequest, Reply<BlobsCollected>),
    Archive(Reply<()>),
    Unarchive(Reply<()>),
    Shutdown(oneshot::Sender<()>),
}

/// Work inbox messages.
#[derive(Debug)]
pub(crate) enum Work {
    Enqueue(EnqueueRequest, Reply<Enqueued>),
    Retry(RetryRequest, Reply<Enqueued>),
}

struct Inner {
    session_id: SessionId,
    control: mpsc::Sender<Control>,
    work: mpsc::Sender<Work>,
    status: StatusWatch,
    index: IndexWatch,
}

/// The handle to one session actor. Cheap to clone; the actor runs while its task runs.
///
/// Every request uses a bounded `try_send`: a full inbox is `Busy`, never a wait.
///
/// # Deadlines and cancellation
///
/// Replies come after the actor's store transaction, bounded by its `store_op_deadline`;
/// callers own their request deadline. Dropping a request future after the message was
/// routed does not undo it: the mutation is durable regardless.
#[derive(Clone)]
pub struct SessionHandle {
    inner: Arc<Inner>,
}

impl fmt::Debug for SessionHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionHandle")
            .field("session_id", &self.inner.session_id)
            .finish_non_exhaustive()
    }
}

impl SessionHandle {
    pub(crate) fn new(
        session_id: SessionId,
        control: mpsc::Sender<Control>,
        work: mpsc::Sender<Work>,
        status: StatusWatch,
        index: IndexWatch,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                session_id,
                control,
                work,
                status,
                index,
            }),
        }
    }

    /// Returns the session.
    pub fn session_id(&self) -> SessionId {
        self.inner.session_id
    }

    /// Enqueues a work item, idempotently per submitter and key.
    ///
    /// # Errors
    ///
    /// `Busy` for a full work inbox, `Unavailable` once the actor stopped, `Archived`
    /// once archived, `IdempotencyConflict` for a key used with another command,
    /// `Unsupported` for a subagent lane or a background key other than `title`,
    /// `NotFound{Blob}`/`NotFound{Turn}` for an unregistered blob or unknown turn,
    /// `Session` with a `Queue` kind for a queue bound, and `Session`/`Timeout`/
    /// `FenceLost` for a store failure, after which the actor stops. Nothing is queued
    /// on error.
    pub async fn enqueue(&self, request: EnqueueRequest) -> Result<Enqueued, Error> {
        let (reply, answer) = oneshot::channel();
        send(&self.inner.work, Work::Enqueue(request, reply), Inbox::Work)?;
        receive(answer).await
    }

    /// Stops what `scope` names (S3-1 §2.5): one transaction marks the targets, then
    /// a running turn drains within `stop_drain_deadline` or is aborted.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `IdempotencyConflict`, `NotFound{Item}` for an unknown
    /// item, and store failures as for [`Self::enqueue`].
    pub async fn stop(&self, request: StopRequest) -> Result<StopAccepted, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::Stop(request, reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// Renames the session: a control record and `TitleSet` in one transaction.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `Archived`, `IdempotencyConflict`, and store failures.
    pub async fn set_title(&self, request: SetTitleRequest) -> Result<TitleAccepted, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::SetTitle(request, reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// Registers a subscription: the cursor is checked and the live sinks attached in
    /// one actor step, so nothing commits between the head read and the attach.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `CursorMismatch` when the cursor is past the head or its
    /// hash differs from the stored one, and store read failures.
    pub async fn subscribe(&self, request: SubscribeRequest) -> Result<Subscription, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::Subscribe(request, reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// The script call that is executing, if any; answered from memory.
    ///
    /// # Errors
    ///
    /// `Busy` for a full control inbox and `Unavailable` once the actor stopped.
    pub async fn open_script(&self) -> Result<Option<session::re_exports::ToolCallId>, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::OpenScript(reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// Asks the actor to close: running items drain, are recorded `interrupted{shutdown}`,
    /// and the lease is released cleanly. Resolves once the actor has closed or stopped.
    ///
    /// # Errors
    ///
    /// `Busy` for a full control inbox. An actor that already stopped is not an error.
    pub async fn shutdown(&self) -> Result<(), Error> {
        let (reply, answer) = oneshot::channel();
        match self.inner.control.try_send(Control::Shutdown(reply)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => return Err(busy(Inbox::Control)),
            Err(TrySendError::Closed(_)) => return Ok(()),
        }
        // A dropped reply means the actor ended some other way, which also closes it.
        let _closed = answer.await;
        Ok(())
    }

    /// Watches the core-derived status.
    pub fn status(&self) -> StatusWatch {
        self.inner.status.clone()
    }

    /// Watches the coalesced index updates for the catalog (S3-3 §8.6).
    pub fn index_updates(&self) -> IndexWatch {
        self.inner.index.clone()
    }
}

pub(super) fn send<T>(sender: &mpsc::Sender<T>, message: T, inbox: Inbox) -> Result<(), Error> {
    sender.try_send(message).map_err(|error| match error {
        TrySendError::Full(_) => busy(inbox),
        TrySendError::Closed(_) => Error::unavailable(),
    })
}

fn busy(inbox: Inbox) -> Error {
    session_runtime_err!(Busy { inbox }, format!("session {inbox} inbox is full"))
}

pub(super) async fn receive<T>(answer: oneshot::Receiver<Result<T, Error>>) -> Result<T, Error> {
    answer.await.map_err(|_dropped| Error::unavailable())?
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SessionHandle>();
    assert_send_sync::<EnqueueRequest>();
    assert_send_sync::<StopRequest>();
};
