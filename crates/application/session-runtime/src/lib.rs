//! The per-session actor (S3-1 §2.3-§2.9, §2.12, §5): the single writer of one session
//! database.
//!
//! [`SessionActor::open`] takes the lease, verifies the whole chain, loads the projections
//! and recovers interrupted items. [`SessionActor::run`] is the actor's task, owned by the
//! caller's supervisor; [`SessionHandle`] is how everything else talks to it.
//!
//! The turn lane runs turns, and `Summarise` through the same model as a child of its own.
//! The turn and workspace lanes run here: tool calls with durable approvals, the
//! project folder (guarded by a writer-preferring RW lock, with each turn's file changes
//! recorded), `Execute` items, output spools and live deltas.
//! The background lane runs `GenerateTitle` (auto-enqueued after the first completed
//! turn of an untitled session); the subagent lane is a later phase and refused with
//! [`ErrorKind::Unsupported`]. Queue edits, retry, the queue feed, the archive gate and
//! blob garbage collection are on [`SessionHandle`].
//!
//! Error kinds: `Busy` (a full inbox), `Unavailable` (the actor is gone), `NotFound`,
//! `IdempotencyConflict`, `InvalidRequest`, `Unsupported`, `CursorMismatch`, `Precondition`,
//! `ApprovalResolved` (a late approval answer, with the first writer's outcome),
//! `PlanRefused` (a plan that cannot be answered now, with the reason),
//! `SummaryChoiceClosed` (a question that was answered or withdrawn before),
//! `Session` (a domain or store error with its kind), `Queue` (a queue rule or bound),
//! `FenceLost`, `Timeout` (`store_op_deadline`), `Port` (a master port failed),
//! `WorkspaceBusy` (`resource_wait_max` expired), `Workspace` (a command did not run),
//! `SessionBusy` (archive while work remains), `Archived` (work on an archived session),
//! `Blob`, `Entropy`, `Internal`.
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
        ApprovalResolved {
            outcome: event_records::ApprovalOutcome,
            by: Option<work_queue::Actor>
        },
        PlanRefused { reason: PlanRefusal },
        SummaryChoiceClosed { end: session::ChoiceEnd, by: work_queue::Actor },
        Session { kind: session::ErrorKind },
        Queue { kind: work_queue::ErrorKind },
        FenceLost,
        Timeout,
        Port,
        WorkspaceBusy,
        Workspace,
        SessionBusy { status: session::SessionStatus },
        Archived,
        Blob,
        Entropy,
        Internal
    }
);

pub use actor::SessionActor;
pub use config::{ActorConfig, ActorConfigParts};
pub use context_usage::{
    ChoiceState, ChoiceWork, ContextMeter, ContextMeterParts, ContextUsageView, SummaryChoiceView,
    WriterOutlook, WriterOutlooks,
};
pub use error::{Inbox, RuntimeEntity};
pub use handle::{
    ApprovalResponded, BlobsCollected, CollectBlobsRequest, EditRequest, Edited, EnqueueRequest,
    Enqueued, PlanOutcome, PlanRefusal, PlanResponded, RespondApprovalRequest, RespondPlanRequest,
    RespondSummaryChoiceRequest, RetryRequest, SessionHandle, SetTitleRequest, StopAccepted,
    StopRequest, StopTargetState, SummaryChoiceResponded, TitleAccepted,
};
pub use live::OutputChunk;
pub use ports::{
    Asker, BaselineEnvironment, CommandEnvironments, MasterResources, ModelPlace, ModelPurpose,
    ModelRequest, ModelResolver, ModelUnusable, NamedModel, PhysicalOperations, ProjectWorkspace,
    ResolvedModel, ResourcePermit, SessionBlobs, SessionPorts, SessionSpool, SessionSpools,
    SpoolKey, StoreBlobs, WorkAgent, WorkGroup, WorkOrigin,
};
pub use publish::{
    ApprovalNotice, IndexUpdate, IndexWatch, OpenChoice, StatusView, StatusWatch, TurnEndNotice,
    WaitingPlan,
};
pub use queue_feed::{
    MAX_INCLUDE_TERMINAL, QueueFeedItem, QueueSubscribeRequest, QueueSubscription,
};
pub use script_files::ScriptFileLimits;
pub use subscription::{
    BlockSnapshot, DeltaMode, DeltaTarget, EndReason, EventCursor, ResetReason, SubscribeRequest,
    Subscription, SubscriptionItem,
};

mod active_slot;
mod actor;
mod config;
mod context_usage;
mod error;
mod handle;
mod ids;
mod live;
mod port;
mod ports;
mod project_folder;
mod prompt;
mod publish;
mod queue_feed;
mod script_files;
mod subscription;
mod work_slots;

pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests;
