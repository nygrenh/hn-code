//! The per-session actor (S3-1 §2.3-§2.8, §5): the single writer of one session database.
//!
//! [`SessionActor::open`] takes the lease, verifies the whole chain, loads the projections
//! and recovers interrupted items. [`SessionActor::run`] is the actor's task, owned by the
//! caller's supervisor; [`SessionHandle`] is how everything else talks to it.
//!
//! P3 runs the turn lane only. Workspace, background and subagent lanes, approvals and
//! tools are later phases; their items are refused with [`ErrorKind::Unsupported`].
//!
//! Error kinds: `Busy` (a full inbox), `Unavailable` (the actor is gone), `NotFound`,
//! `IdempotencyConflict`, `InvalidRequest`, `Unsupported`, `CursorMismatch`, `Precondition`,
//! `Session` (a domain or store error with its kind), `Queue` (a queue rule or bound), `FenceLost`, `Timeout`
//! (`store_op_deadline`), `Port` (a master port failed), `Blob`, `Entropy`, `Internal`.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    session_runtime_err {
        Busy { inbox: Inbox },
        Unavailable,
        NotFound { entity: RuntimeEntity },
        IdempotencyConflict,
        InvalidRequest { field: &'static str },
        Unsupported { feature: &'static str },
        CursorMismatch,
        Precondition { state: work_queue::StateKind },
        Session { kind: session::ErrorKind },
        Queue { kind: work_queue::ErrorKind },
        FenceLost,
        Timeout,
        Port,
        Blob,
        Entropy,
        Internal
    }
);

pub use actor::SessionActor;
pub use config::{ActorConfig, ActorConfigParts};
pub use error::{Inbox, RuntimeEntity};
pub use handle::{
    EnqueueRequest, Enqueued, SessionHandle, SetTitleRequest, StopAccepted, StopRequest,
    StopTargetState, TitleAccepted,
};
pub use ports::{
    MasterResources, ModelResolver, ResolvedModel, ResourcePermit, SessionBlobs, SessionPorts,
    StoreBlobs,
};
pub use publish::{IndexUpdate, IndexWatch, StatusView, StatusWatch, TurnEndNotice};
pub use subscription::{
    BlockSnapshot, DeltaMode, EndReason, EventCursor, ResetReason, SubscribeRequest, Subscription,
    SubscriptionItem,
};

mod actor;
mod config;
mod error;
mod handle;
mod ids;
mod live;
mod port;
mod ports;
mod publish;
mod subscription;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
