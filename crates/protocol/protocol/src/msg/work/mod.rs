//! Work items (0x0401-0x0417, S3-2 §3.5). Acceptance means durably queued;
//! later failures are durable outcomes, never RPC errors.
use crate::prelude::*;

use id_base::{IdempotencyKey, ItemId, SessionId};
use serde::{Deserialize, Serialize};

use crate::types::{Replayed, TurnOverrides};

pub(crate) use item::MAX_PLAN_NOTE;
pub use item::{
    CarryOutPlanItem, EditAndResendItem, ExecuteItem, MAX_APPROVAL_TIMEOUT_S,
    MIN_APPROVAL_TIMEOUT_S, ProfileChoice, RegenerateItem, SelectContextRootItem,
    SetActiveBranchItem, SetPolicyItem, SetTitleItem, StopItem, StopScope, SummariseItem,
    TimeoutChoice, TurnItem,
};
pub use summary::{LaneW, WorkItemPayload, WorkItemSummary};

mod item;
mod summary;

/// Declares an `Enqueue*` request: `session_id, idempotency_key, item`.
macro_rules! enqueue {
    ($($(#[$meta:meta])* $name:ident($item:ty) => $kind:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            /// The session.
            pub session_id: SessionId,
            /// Idempotency key (session scope).
            pub idempotency_key: IdempotencyKey,
            /// The item payload.
            pub item: $item,
        }

        impl Validate for $name {
            fn validate(&self) -> Result<(), Error> {
                self.item.validate()
            }
        }

        wire_body! { $name => $kind }
    )+};
}

enqueue! {
    /// Appends a turn to the turn lane, or steers the running turn (0x0401).
    EnqueueTurn(TurnItem) => ENQUEUE_TURN;
    /// Regenerates a turn (0x0403).
    EnqueueRegenerate(RegenerateItem) => ENQUEUE_REGENERATE;
    /// Edits and resends a turn (0x0405).
    EnqueueEditAndResend(EditAndResendItem) => ENQUEUE_EDIT_AND_RESEND;
    /// Switches the active branch in the turn lane (0x0409).
    EnqueueSetActiveBranch(SetActiveBranchItem) => ENQUEUE_SET_ACTIVE_BRANCH;
    /// Has the session's model summarise the conversation (0x0415).
    EnqueueSummarise(SummariseItem) => ENQUEUE_SUMMARISE;
    /// Undoes a summary, or selects one again (0x0417).
    EnqueueSelectContextRoot(SelectContextRootItem) => ENQUEUE_SELECT_CONTEXT_ROOT;
    /// Edits the session policy in the turn lane (0x040B).
    EnqueueSetPolicy(SetPolicyItem) => ENQUEUE_SET_POLICY;
    /// Runs a command in the project folder (0x040D).
    EnqueueExecute(ExecuteItem) => ENQUEUE_EXECUTE;
}

/// Retries a failed, interrupted or stopped item as a new linked item (0x0407).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnqueueRetry {
    /// The session.
    pub session_id: SessionId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
    /// The item to retry.
    pub item_id: ItemId,
    /// New overrides for a turn item; `None` = keep the original.
    pub overrides: Option<TurnOverrides>,
}

/// Queues title generation in the background lane (0x0413).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnqueueGenerateTitle {
    /// The session.
    pub session_id: SessionId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
}

/// Answer to every `Enqueue*` (0x0402).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enqueued {
    /// The new item.
    pub item: WorkItemSummary,
    /// Queue feed cursor of this change.
    pub queue_change_seq: u64,
    /// Replay marker.
    pub replayed: Replayed,
}

impl Validate for Enqueued {
    fn validate(&self) -> Result<(), Error> {
        self.item.validate()
    }
}

no_bounds!(EnqueueRetry, EnqueueGenerateTitle);

wire_body! {
    Enqueued => ENQUEUED,
    EnqueueRetry => ENQUEUE_RETRY,
    EnqueueGenerateTitle => ENQUEUE_GENERATE_TITLE,
}
