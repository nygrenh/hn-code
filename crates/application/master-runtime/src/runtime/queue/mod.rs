//! Queue commands and reads routed to a session's actor (S3-1 §2.4, §2.6).
use crate::prelude::*;

use std::fmt;

use id_base::{ItemId, SessionId};
use session::QueueSnapshot;
use session_runtime::{
    EditRequest, Edited, Enqueued, QueueFeedItem, QueueSubscribeRequest, QueueSubscription,
    RetryRequest,
};
use work_queue::{ItemHistory, WorkItem};

use super::MasterRuntime;
use crate::supervisor::ActivityLease;

impl MasterRuntime {
    /// Moves, replaces, re-options or cancels a queued item, preconditioned on its revision.
    ///
    /// # Errors
    ///
    /// As [`Self::enqueue`]; `Session` with `NotFound{Item}` for an unknown item and a
    /// `Queue` kind for a broken queue rule (`StaleRevision{current}`, `NotQueued{state}`,
    /// `AnchorNotInLane`, `InvalidAnchor`, `KindMismatch`, `InvalidItem`, `QueueLimit`).
    /// Nothing changes on error.
    ///
    /// # Cancellation
    ///
    /// Once routed, the edit is durable even if the caller stops waiting.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn edit_item(
        &self,
        session_id: SessionId,
        request: EditRequest,
    ) -> Result<Edited, Error> {
        let actor = self.working(session_id).await?;
        actor
            .handle
            .edit(request)
            .await
            .map_err(|source| Error::session(source, "queue edit failed"))
    }

    /// Retries a failed, interrupted or stopped item as a new linked item at its lane tail.
    ///
    /// # Errors
    ///
    /// As [`Self::enqueue`]; `Session` with `NotFound{Item}` and a `Queue` kind with
    /// `NotRetryable{state}`, `InvalidItem` or `QueueLimit`. Nothing is queued on error.
    ///
    /// # Cancellation
    ///
    /// Once routed, the retry is durable even if the caller stops waiting.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn retry(
        &self,
        session_id: SessionId,
        request: RetryRequest,
    ) -> Result<Enqueued, Error> {
        let actor = self.working(session_id).await?;
        actor
            .handle
            .retry(request)
            .await
            .map_err(|source| Error::session(source, "retry failed"))
    }

    /// Subscribes to a session's queue feed. The actor stays open while it is held.
    ///
    /// # Errors
    ///
    /// `Catalog` for an unknown session, `SessionUnavailable` for unusable files, `Busy`
    /// for a full inbox, and `Session` with `CursorMismatch` for a cursor past the
    /// session's queue position or `InvalidRequest{include_terminal}`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn subscribe_queue(
        &self,
        session_id: SessionId,
        request: QueueSubscribeRequest,
    ) -> Result<SessionQueueFeed, Error> {
        let actor = self.readable(session_id).await?;
        let inner = actor
            .handle
            .subscribe_queue(request)
            .await
            .map_err(|source| Error::session(source, "queue subscribe failed"))?;
        Ok(SessionQueueFeed {
            inner,
            _lease: actor.lease,
        })
    }

    /// Reads every live item and the `include_terminal` newest finished ones.
    ///
    /// # Errors
    ///
    /// As [`Self::subscribe_queue`], and store read failures. No side effects.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_queue(
        &self,
        session_id: SessionId,
        include_terminal: u16,
    ) -> Result<QueueSnapshot, Error> {
        let actor = self.readable(session_id).await?;
        actor
            .handle
            .list_queue(include_terminal)
            .await
            .map_err(|source| Error::session(source, "queue not listed"))
    }

    /// Reads one item in any state.
    ///
    /// # Errors
    ///
    /// As [`Self::subscribe_queue`]; `Session` with `NotFound{Item}`. No side effects.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn work_item(&self, session_id: SessionId, item: ItemId) -> Result<WorkItem, Error> {
        let actor = self.readable(session_id).await?;
        actor
            .handle
            .work_item(item)
            .await
            .map_err(|source| Error::session(source, "work item not read"))
    }

    /// Reads up to `limit` newest attempts of `item` and newest items retrying it, each
    /// oldest first. Read after [`Self::work_item`], not in its snapshot.
    ///
    /// # Errors
    ///
    /// As [`Self::subscribe_queue`]. No side effects.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn item_history(
        &self,
        session_id: SessionId,
        item: ItemId,
        limit: u16,
    ) -> Result<ItemHistory, Error> {
        let actor = self.readable(session_id).await?;
        actor
            .handle
            .item_history(item, limit)
            .await
            .map_err(|source| Error::session(source, "item history not read"))
    }

    /// A session whose files are usable, archived or not, with its actor open.
    async fn readable(&self, session_id: SessionId) -> Result<crate::supervisor::Activated, Error> {
        let entry = self.get_session(session_id).await?;
        if !matches!(entry.parts().availability, catalog::SessionAvailability::Ok) {
            return Err(Error::unavailable("session files are not available"));
        }
        self.activate(session_id).await
    }
}

/// A session's queue feed. Holding it keeps the session's actor open.
pub struct SessionQueueFeed {
    inner: QueueSubscription,
    _lease: ActivityLease,
}

impl fmt::Debug for SessionQueueFeed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionQueueFeed")
            .field("head_change_seq", &self.inner.head_change_seq())
            .finish_non_exhaustive()
    }
}

impl SessionQueueFeed {
    /// The next item: a snapshot or the changes since the cursor, `Live`, then live
    /// changes; `None` after `Reset` or `Ended`.
    ///
    /// # Errors
    ///
    /// `Session` with the actor's kind for a store read failure or deadline; the feed
    /// is then unusable.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe: rows are re-read by position. Waits for live changes without a
    /// deadline of its own; select against the caller's.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn next(&mut self) -> Result<Option<QueueFeedItem>, Error> {
        self.inner
            .next()
            .await
            .map_err(|source| Error::session(source, "queue feed failed"))
    }

    /// The queue position at registration.
    pub const fn head_change_seq(&self) -> u64 {
        self.inner.head_change_seq()
    }
}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<SessionQueueFeed>();
};
