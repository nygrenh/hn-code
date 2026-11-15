//! The per-session queue feed (S3-2 `SubscribeQueue`, S3-3 §3.3): changes after a
//! cursor, or a snapshot when the cursor is below the retention floor.
use crate::prelude::*;

use std::{fmt, sync::Arc, time::Duration};

use session::{QueueChange, QueueRead, QueueSnapshot, SessionDb};
use tokio::sync::watch;
use work_queue::WorkItem;

use crate::{EndReason, ResetReason, actor::bounded_store};

/// Most recently finished items a snapshot may include.
pub const MAX_INCLUDE_TERMINAL: u16 = 64;

/// A queue subscription request.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct QueueSubscribeRequest {
    /// The last `change_seq` the subscriber holds; `None` starts with a snapshot.
    pub from: Option<u64>,
    /// Finished items a snapshot includes, newest first, at most [`MAX_INCLUDE_TERMINAL`].
    pub include_terminal: u16,
}

/// One thing a queue subscriber receives, in order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueueFeedItem {
    /// Replaces the subscriber's queue: every live item and the newest finished ones,
    /// as of `change_seq`. Changes after it follow.
    Snapshot {
        /// The position the rows reflect.
        change_seq: u64,
        /// The rows.
        items: Vec<WorkItem>,
    },
    /// Items changed since the last position delivered, each at its current row, in
    /// `change_seq` order. A row may repeat one already held: compare revisions.
    Changes(Vec<QueueChange>),
    /// Catch-up is over at `change_seq`; later items are live.
    Live {
        /// The position delivered so far.
        change_seq: u64,
    },
    /// The subscription is dead; resubscribe from `resume_from`.
    Reset {
        /// Why.
        reason: ResetReason,
        /// The last position delivered.
        resume_from: u64,
    },
    /// The subscription is over.
    Ended {
        /// Why.
        reason: EndReason,
    },
}

/// The newest committed queue position, as the actor publishes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct QueueHead {
    pub(crate) change_seq: u64,
    pub(crate) closed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    CatchUp,
    Live,
    Done,
}

/// What the actor attaches at registration.
pub(crate) struct QueueAttach {
    pub(crate) db: Arc<dyn SessionDb>,
    pub(crate) store_deadline: Duration,
    pub(crate) head: watch::Receiver<QueueHead>,
    pub(crate) request: QueueSubscribeRequest,
}

/// A live queue subscription. Pull-paced and coalescing: every read is the current
/// rows since the last delivered position, so a slow subscriber holds no backlog.
pub struct QueueSubscription {
    db: Arc<dyn SessionDb>,
    store_deadline: Duration,
    head: watch::Receiver<QueueHead>,
    head_at_registration: u64,
    include_terminal: u16,
    /// `None` until the first snapshot or delta fixed a position.
    delivered: Option<u64>,
    phase: Phase,
}

impl fmt::Debug for QueueSubscription {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("QueueSubscription")
            .field("head", &self.head_at_registration)
            .field("delivered", &self.delivered)
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

impl QueueSubscription {
    pub(crate) fn new(mut attach: QueueAttach) -> Self {
        let head_at_registration = attach.head.borrow_and_update().change_seq;
        Self {
            db: attach.db,
            store_deadline: attach.store_deadline,
            head: attach.head,
            head_at_registration,
            include_terminal: attach.request.include_terminal,
            delivered: attach.request.from,
            phase: Phase::CatchUp,
        }
    }

    /// Returns the queue position at registration.
    pub const fn head_change_seq(&self) -> u64 {
        self.head_at_registration
    }

    /// Returns the next item, or `None` after `Reset` or `Ended`.
    ///
    /// Order: a `Snapshot` when there was no cursor or it fell below the retention floor,
    /// then `Changes` since the cursor, `Live`, and live `Changes` (or a fresh `Snapshot`
    /// should the subscriber fall below the floor again).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Session`] when a store read failed and [`ErrorKind::Timeout`] past
    /// `store_op_deadline`. The subscription is then unusable; resubscribe.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe: rows are re-read by position, so dropping the future loses nothing.
    /// Waits for live changes without a deadline.
    pub async fn next(&mut self) -> Result<Option<QueueFeedItem>, Error> {
        loop {
            match self.phase {
                Phase::Done => return Ok(None),
                Phase::CatchUp => {
                    if let Some(item) = self.read().await? {
                        return Ok(Some(item));
                    }
                    self.phase = Phase::Live;
                    return Ok(Some(QueueFeedItem::Live {
                        change_seq: self.position(),
                    }));
                }
                Phase::Live => {
                    if let Some(end) = self.wait().await {
                        self.phase = Phase::Done;
                        return Ok(Some(end));
                    }
                    // Everything up to `seen` committed before this read began.
                    let seen = self.head.borrow().change_seq;
                    match self.read().await {
                        Ok(Some(item)) => return Ok(Some(item)),
                        Ok(None) => self.delivered = Some(self.position().max(seen)),
                        // The store closes with the actor; that is the end, not a fault.
                        Err(_) if self.head.borrow().closed => {
                            self.phase = Phase::Done;
                            return Ok(Some(QueueFeedItem::Ended {
                                reason: EndReason::Shutdown,
                            }));
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
        }
    }

    fn position(&self) -> u64 {
        self.delivered.unwrap_or_default()
    }

    /// One read: a snapshot, the changes since the position, or nothing new.
    async fn read(&mut self) -> Result<Option<QueueFeedItem>, Error> {
        let Some(from) = self.delivered else {
            return self.snapshot().await.map(Some);
        };
        let read = bounded_store(
            self.store_deadline,
            self.db.read_queue_since(from),
            "queue feed read failed",
        )
        .await?;
        match read {
            QueueRead::SnapshotRequired => self.snapshot().await.map(Some),
            QueueRead::Delta(delta) if delta.changes.is_empty() => Ok(None),
            QueueRead::Delta(delta) => {
                let last = delta.changes.iter().map(|change| change.change_seq).max();
                self.delivered = last.map(|last| last.max(from)).or(Some(from));
                Ok(Some(QueueFeedItem::Changes(delta.changes)))
            }
        }
    }

    async fn snapshot(&mut self) -> Result<QueueFeedItem, Error> {
        let QueueSnapshot { meta, items } = bounded_store(
            self.store_deadline,
            self.db.queue_snapshot(u32::from(self.include_terminal)),
            "queue snapshot read failed",
        )
        .await?;
        let change_seq = meta.next_change_seq.saturating_sub(1);
        self.delivered = Some(change_seq);
        Ok(QueueFeedItem::Snapshot { change_seq, items })
    }

    /// Waits for a newer head; returns the terminal item once the actor is gone and
    /// every committed change was read.
    async fn wait(&mut self) -> Option<QueueFeedItem> {
        loop {
            let current = *self.head.borrow_and_update();
            if current.change_seq > self.position() {
                return None;
            }
            if current.closed {
                return Some(QueueFeedItem::Ended {
                    reason: EndReason::Shutdown,
                });
            }
            if self.head.changed().await.is_err() {
                // A watch dropped without a close means the actor failed.
                let closed = self.head.borrow().closed;
                return Some(if closed {
                    QueueFeedItem::Ended {
                        reason: EndReason::Shutdown,
                    }
                } else {
                    QueueFeedItem::Reset {
                        reason: ResetReason::SourceRestarted,
                        resume_from: self.position(),
                    }
                });
            }
        }
    }
}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<QueueSubscription>();
    assert_send::<QueueFeedItem>();
};
