//! Queue edits, retry, queue reads and the archive gate, in domain terms.
use crate::prelude::*;

use session::{
    QueueSnapshot,
    re_exports::{BlobRef, IdempotencyKey, ItemId},
};
use tokio::sync::oneshot;
use work_queue::{Actor, EditCommand, ItemHistory, RetryCommand, WorkItem};

use crate::{Enqueued, Inbox, QueueSubscribeRequest, QueueSubscription, SessionHandle};

use super::{Control, Work, receive, send};

/// Edit a queued item (control inbox): move, replace, set options or cancel.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditRequest {
    /// The validated edit, preconditioned on the item's own revision.
    pub command: EditCommand,
    /// Who edits; set by the endpoint from the connection.
    pub by: Actor,
    /// The idempotency key.
    pub key: IdempotencyKey,
    /// Finished uploads a replacement may adopt, as for
    /// [`EnqueueRequest::uploads`](crate::EnqueueRequest::uploads).
    pub uploads: Vec<BlobRef>,
}

/// An applied edit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Edited {
    /// The item after the edit, or as it is now for a replay.
    pub item: WorkItem,
    /// The queue feed position of the edit; `0` for a replay.
    pub queue_change_seq: u64,
    /// The key was seen before with the same command.
    pub replayed: bool,
}

/// Retry a terminal item (work inbox).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetryRequest {
    /// The item and the new overrides.
    pub command: RetryCommand,
    /// Who retries.
    pub by: Actor,
    /// The idempotency key.
    pub key: IdempotencyKey,
}

impl SessionHandle {
    /// Edits a queued item, idempotently per submitter and key. There is no session-wide
    /// precondition: only the item's own revision (S3-1 §2.4).
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `Archived`, `IdempotencyConflict`, `NotFound{Item}` for an
    /// unknown item, `NotFound{Blob}`/`NotFound{Turn}` for a replacement naming either,
    /// and `Queue` with the rule broken: `StaleRevision{current}`, `NotQueued{state}`,
    /// `AnchorNotInLane`, `InvalidAnchor`, `KindMismatch`, `InvalidItem`, `QueueLimit`.
    /// Store failures stop the actor as for [`Self::enqueue`]. Nothing changes on error.
    pub async fn edit(&self, request: EditRequest) -> Result<Edited, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::Edit(Box::new(request), reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// Retries a `Failed`, `Interrupted` or `Stopped` item: a new item at its lane's tail
    /// with the original payload and `retry_of`. The original is never changed and
    /// nothing it did is re-run; a retried turn supersedes the original's turn.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `Archived`, `IdempotencyConflict`, `NotFound{Item}`,
    /// `Unsupported` for a lane this version does not run, and `Queue` with
    /// `NotRetryable{state}`, `InvalidItem` (overrides on a kind without them) or
    /// `QueueLimit`. Store failures as for [`Self::enqueue`].
    pub async fn retry(&self, request: RetryRequest) -> Result<Enqueued, Error> {
        let (reply, answer) = oneshot::channel();
        send(&self.inner.work, Work::Retry(request, reply), Inbox::Work)?;
        receive(answer).await
    }

    /// Registers a queue subscription; the cursor is checked against the current
    /// position in the same actor step.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `CursorMismatch` for a cursor past the current position,
    /// and `InvalidRequest{include_terminal}` above
    /// [`MAX_INCLUDE_TERMINAL`](crate::MAX_INCLUDE_TERMINAL).
    pub async fn subscribe_queue(
        &self,
        request: QueueSubscribeRequest,
    ) -> Result<QueueSubscription, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::SubscribeQueue(request, reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// Reads every live item and the `include_terminal` newest finished ones, with the
    /// queue position they reflect, in one read.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `InvalidRequest{include_terminal}`, and store read
    /// failures. No side effects.
    pub async fn list_queue(&self, include_terminal: u16) -> Result<QueueSnapshot, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::ListQueue(include_terminal, reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// Reads one item in any state.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `NotFound{Item}`, and store read failures.
    pub async fn work_item(&self, item: ItemId) -> Result<WorkItem, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::ReadItem(item, reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// Reads up to `limit` newest attempts of `item` and newest items retrying it, each
    /// oldest first; an unknown item has an empty history.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, and store read failures. No side effects.
    pub async fn item_history(&self, item: ItemId, limit: u16) -> Result<ItemHistory, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::ReadHistory(item, limit, reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }

    /// Closes the work gate for an archive (S3-3 §8.2): checked atomically in the actor
    /// loop that no item is queued, running or stopping and no approval is pending.
    /// Afterwards every work command fails `Archived`; reads and subscriptions go on.
    /// Idempotent; the gate is in memory, so the catalog commit follows and the
    /// supervisor evicts the actor.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, and `SessionBusy{status}` while work remains; the gate
    /// stays open then.
    pub async fn archive(&self) -> Result<(), Error> {
        let (reply, answer) = oneshot::channel();
        send(&self.inner.control, Control::Archive(reply), Inbox::Control)?;
        receive(answer).await
    }

    /// Reopens the work gate; idempotent.
    ///
    /// # Errors
    ///
    /// `Busy` and `Unavailable`.
    pub async fn unarchive(&self) -> Result<(), Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::Unarchive(reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<EditRequest>();
    assert_send_sync::<RetryRequest>();
};
