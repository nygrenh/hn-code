//! Work items, lanes, resources and scheduling for one session (S3-1 §2.4-§2.7).
//!
//! This crate is pure: no I/O, no async runtime, no Serde, no protocol types.
//! [`WorkQueue`] plans every change against its current state and returns
//! [`QueueMutation`]s. The caller commits them and only then calls
//! [`WorkQueue::apply`], so in-memory state never runs ahead of the store.
//!
//! - [`ItemState`] with [`Transition`] is the validated state machine.
//! - [`select_runnable`] is the scheduler. It decides on a copy of the
//!   [`ResourceTable`], so it never holds anything.
//! - [`classify_interruption`] and [`WorkQueue::plan_recovery`] are the crash rules.
//! - [`WorkCommand::digest`] is the idempotency digest over validated commands.
//!
//! ```
//! use hn_code_work_queue::{
//!     Actor, Attribution, Delivery, EnqueueCommand, ItemPayload, Lane, LaneLimits, MessageContent,
//!     QueueConfig, QueueLimits, ResourceCapacity, ResourceTable, TurnMessage, TurnOverrides,
//!     TurnPayload, WorkQueue, re_exports::{ItemId, ProjectId, Timestamp},
//! };
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let config = QueueConfig { project: ProjectId::from_bytes([1; 16]), limits: QueueLimits::default() };
//! let mut queue = WorkQueue::restore(config, Vec::new())?;
//! let by = Attribution { by: Actor::Master, at: Timestamp::from_unix_millis(0)? };
//!
//! let content = MessageContent::inline("fix the test")?;
//! let payload = ItemPayload::Turn(TurnPayload::Turn(TurnMessage::new(content, Vec::new())?));
//! let command = EnqueueCommand::new(Lane::Turn, payload, TurnOverrides::default(), Delivery::NextTurn)?;
//! let item = ItemId::from_bytes([2; 16]);
//! queue.apply([queue.enqueue(item, &command, by)?]);
//!
//! let table = ResourceTable::new(ResourceCapacity { max_processes: 8, max_model_per_profile: 4, session_active: 1 });
//! let schedule = queue.select_runnable(&[], &table, &LaneLimits::default());
//! assert_eq!(schedule.runnable_items().collect::<Vec<_>>(), [item]);
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]

use id_base::ItemId;

error_base::define_error!(
    Error,
    ErrorKind,
    work_queue_err {
        InvalidValue { field: &'static str },
        InvalidItem { field: &'static str },
        InvalidTransition { from: StateKind, transition: TransitionKind },
        ItemNotFound { item: ItemId },
        DuplicateItem { item: ItemId },
        NotQueued { item: ItemId, state: StateKind },
        StaleRevision { expected: ItemRevision, current: ItemRevision },
        AnchorNotInLane { anchor: ItemId },
        InvalidAnchor { anchor: ItemId, state: StateKind },
        KindMismatch { current: ItemKind, requested: ItemKind },
        NotRetryable { item: ItemId, state: StateKind },
        NotLaneHead { item: ItemId },
        NotRecoverable { item: ItemId, state: StateKind },
        QueueLimit { limit: QueueLimitKind },
        ResourceBusy { resource: Resource }
    }
);

pub use actor::{Actor, Attribution};
pub use command::{EditCommand, EnqueueCommand, MoveTo, RetryCommand, WorkCommand};
pub use history::{AttemptSummary, ItemHistory};
pub use idempotency::{CommandDigest, CommandDigestBuilder, CommandKind};
pub use item::{
    Delivery, ItemRevision, LanePosition, Mode, TurnOverrides, WorkItem, WorkItemParts,
};
pub use lane::{Lane, LaneKey, LaneKind};
pub use payload::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, ApplyStrategy, ApplyTarget, ApprovalTimeout, Argv,
    Attachment, AttachmentName, BackgroundPayload, BranchName, CommitMessage, ContentPreview,
    ControlPayload, Effect, ExecuteCommand, ExecuteTimeout, InlineText, ItemFamily, ItemKind,
    ItemPayload, MessageContent, PolicyRuleChange, ProfileChoice, RulePattern, SetPolicy,
    StopScope, TimeoutChoice, Title, TurnMessage, TurnPayload, WorkingDir, WorkspacePayload,
};
pub use queue::{
    FinishOutcome, QueueChangeKind, QueueConfig, QueueLimitKind, QueueLimits, QueueMutation,
    StopPlan, StopTarget, WorkQueue,
};
pub use recovery::{
    AttemptAction, AttemptState, ExecutionAttempt, Interruption, RecoveredItem, RecoveryPlan,
    Requeue, classify_interruption,
};
pub use resource::{
    Holding, Resource, ResourceCapacity, ResourceKind, ResourceMode, ResourceRequest, ResourceSet,
    ResourceTable, admission_resources,
};
pub use scheduler::{
    Blocked, BlockedOn, Contender, Grant, LaneLimits, Schedule, ToolCallWait, lane_head,
    select_runnable,
};
pub use state::{
    Effects, EndedBy, FailureClass, FailureMessage, InterruptReason, ItemState, StateKind,
    Transition, TransitionKind,
};

// Declared first so its macros are in textual scope for every module.
#[macro_use]
mod text;

mod actor;
mod command;
mod history;
mod idempotency;
mod item;
mod lane;
mod payload;
mod queue;
mod recovery;
mod resource;
mod scheduler;
mod state;

pub mod prelude;
pub mod re_exports;
