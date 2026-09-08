//! Session lifecycle and the open repository port used by application and
//! persistence adapters.
//!
//! [`Session`] owns lifecycle and event-log invariants. Snapshots, inputs, and
//! idempotency keys expose accessors rather than representation-bearing public
//! fields. [`SessionRepository`] is intentionally open for downstream storage
//! implementations; implementations must be `Send + Sync` and return futures
//! tied to the borrowed repository.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    session_err {
        InvalidLifecycle,
        InvalidEventLog,
        InvalidQueue,
        QueueCapacity,
        Entropy
    }
);

pub use id_base::CommandIdentity;
pub use id_base::{EventId, RequestId, SessionId};
pub use model::{
    AppendResult, Checkpoint, CreateResult, EventInput, ExecutionAttemptReservation,
    IdempotencyKey, Session, SessionSnapshot, SessionStatus,
};
pub use queue::{
    MAX_QUEUE_CHANGE_PAGE_ITEMS, MAX_QUEUE_CONTROL_TEXT_BYTES, MAX_QUEUE_EXECUTE_ARGUMENTS,
    MAX_QUEUE_EXECUTE_ENVIRONMENT, MAX_QUEUE_EXECUTE_ITEM_BYTES, MAX_QUEUE_EXECUTE_OUTPUT_BYTES,
    MAX_QUEUE_EXECUTE_TIMEOUT_MS, MAX_QUEUE_LIST_PAGE_ITEMS, MAX_QUEUE_MESSAGE_BYTES,
    MAX_QUEUE_WAITING_ITEMS, MAX_QUEUE_WAITING_PAYLOAD_BYTES, QueueChange, QueueChangePage,
    QueueChangeSequence, QueueChangesResult, QueueClaim, QueueCompletionOutcome,
    QueueEditOperation, QueueEnqueueRequest, QueueEnqueueResult, QueueExecutePayload,
    QueueItemDetail, QueueItemId, QueueItemKind, QueueItemPayload, QueueItemState,
    QueueItemSummary, QueueLeaseFence, QueueListPage, QueueMoveAnchor, QueuePosition,
    QueueRepository, QueueRepositoryErrorKind, QueueRevision, QueueWorkerId, QueueWorkerLease,
};
pub use repository::{
    MAX_SESSION_EVENT_PAGE_EVENTS, MAX_SESSION_LIST_PAGE_SESSIONS, SessionEventPage,
    SessionListPage, SessionRepository, SessionSummary,
};

mod lifecycle;
mod model;
mod queue;
mod repository;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
