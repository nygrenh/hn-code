//! Queue edits, stop and queue reads (0x0421-0x0444, S3-2 §3.5).
use crate::prelude::*;

use id_base::{IdempotencyKey, ItemId, SessionId};
use serde::{Deserialize, Serialize};

use crate::msg::work::{StopScope, WorkItemPayload, WorkItemSummary};
use crate::types::{
    AttachmentRefW, AttemptState, Delivery, ItemStateW, MAX_ATTACHMENTS, MessageContent, OpenEnum,
    Page, Replayed, TurnOverrides, UnixMillis,
};
use crate::validate::{BoundReason, bound, count, list, range};

/// Most terminal items a queue read may include.
pub const MAX_INCLUDE_TERMINAL: u16 = 64;
const MAX_STOP_TARGETS: usize = 256;
const MAX_QUEUE_PAGE: usize = 256 + MAX_INCLUDE_TERMINAL as usize;
/// Most attempts a `WorkItemDetail` carries.
pub const MAX_ATTEMPTS: u16 = 32;
/// Most linked retries a `WorkItemDetail` carries.
pub const MAX_LINKED: u16 = 32;

/// Where `MoveQueueItem` puts an item. Variant order is append-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum MoveTo {
    /// Lane head.
    Head,
    /// Lane tail.
    Tail,
    /// Before an item of the same lane.
    Before(ItemId),
    /// After an item of the same lane.
    After(ItemId),
}

/// Moves a queued item within its lane (0x0421).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveQueueItem {
    /// The session.
    pub session_id: SessionId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
    /// The item.
    pub item_id: ItemId,
    /// Item revision precondition.
    pub expected_revision: u32,
    /// Destination.
    pub to: MoveTo,
}

/// Answer to queue edits (0x0422).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueItemEdited {
    /// The item after the edit.
    pub item: WorkItemSummary,
    /// Queue feed cursor of this change.
    pub queue_change_seq: u64,
    /// Replay marker.
    pub replayed: Replayed,
}

impl Validate for QueueItemEdited {
    fn validate(&self) -> Result<(), Error> {
        self.item.validate()
    }
}

/// Replaces a queued turn-family item's content (0x0423).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplaceQueueItem {
    /// The session.
    pub session_id: SessionId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
    /// The item.
    pub item_id: ItemId,
    /// Item revision precondition.
    pub expected_revision: u32,
    /// New content.
    pub content: MessageContent,
    /// New attachments, at most 16.
    pub attachments: Vec<AttachmentRefW>,
}

impl Validate for ReplaceQueueItem {
    fn validate(&self) -> Result<(), Error> {
        self.content.validate()?;
        list("attachments", &self.attachments, 0, MAX_ATTACHMENTS)
    }
}

/// Changes delivery or overrides of a queued turn; `None` = unchanged (0x0425).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetQueueItemOptions {
    /// The session.
    pub session_id: SessionId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
    /// The item.
    pub item_id: ItemId,
    /// Item revision precondition.
    pub expected_revision: u32,
    /// New delivery.
    pub delivery: Option<Delivery>,
    /// New overrides.
    pub overrides: Option<TurnOverrides>,
}

/// Cancels a queued item; running items need `Stop` (0x0427).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelQueueItem {
    /// The session.
    pub session_id: SessionId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
    /// The item.
    pub item_id: ItemId,
    /// Item revision precondition; `None` = unconditional.
    pub expected_revision: Option<u32>,
}

/// Stops running or queued work via the control inbox (0x0431).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    /// The session.
    pub session_id: SessionId,
    /// Idempotency key.
    pub idempotency_key: IdempotencyKey,
    /// Target.
    pub scope: StopScope,
}

/// One item affected by a stop.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopTargetW {
    /// The item.
    pub item_id: ItemId,
    /// Its state after the stop record.
    pub state: ItemStateW,
}

impl Validate for StopTargetW {
    fn validate(&self) -> Result<(), Error> {
        self.state.validate()
    }
}

/// Answer to `Stop` (0x0432).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopAccepted {
    /// The control-lane stop item.
    pub stop_item_id: ItemId,
    /// Affected items, at most 256.
    pub targets: Vec<StopTargetW>,
    /// Replay marker.
    pub replayed: Replayed,
}

impl Validate for StopAccepted {
    fn validate(&self) -> Result<(), Error> {
        list("targets", &self.targets, 0, MAX_STOP_TARGETS)
    }
}

/// One-shot queue read for scripting (0x0441).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListQueue {
    /// The session.
    pub session_id: SessionId,
    /// Recent terminal items to include, 0..64.
    pub include_terminal: u16,
}

impl Validate for ListQueue {
    fn validate(&self) -> Result<(), Error> {
        range(
            "include_terminal",
            self.include_terminal,
            0,
            MAX_INCLUDE_TERMINAL,
        )
    }
}

/// Answer to `ListQueue`; `page: More` means use `SubscribeQueue` (0x0442).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuePage {
    /// Items.
    pub items: Vec<WorkItemSummary>,
    /// Queue feed cursor.
    pub queue_change_seq: u64,
    /// Whether the queue was truncated.
    pub page: Page,
}

impl Validate for QueuePage {
    fn validate(&self) -> Result<(), Error> {
        list("items", &self.items, 0, MAX_QUEUE_PAGE)
    }
}

/// Reads one work item (0x0443).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetWorkItem {
    /// The session.
    pub session_id: SessionId,
    /// The item.
    pub item_id: ItemId,
}

/// One execution attempt of an item.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptW {
    /// Attempt number.
    pub attempt: u16,
    /// Start time.
    pub started_at_ms: UnixMillis,
    /// Finish time.
    pub finished_at_ms: Option<UnixMillis>,
    /// Attempt state.
    pub state: AttemptState,
}

/// One item in detail (0x0444).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkItemDetail {
    /// Summary.
    pub item: WorkItemSummary,
    /// Payload ([`crate::WorkItemPayload`]; tag = item kind).
    pub payload: OpenEnum,
    /// Attempts, at most 32.
    pub attempts: Vec<AttemptW>,
    /// Linked retries, at most 32.
    pub linked: Vec<ItemId>,
}

impl Validate for WorkItemDetail {
    fn validate(&self) -> Result<(), Error> {
        self.item.validate()?;
        let payload = match WorkItemPayload::from_open(&self.payload) {
            Ok(Some(payload)) => payload,
            Ok(None) | Err(_) => return Err(bound("payload", BoundReason::Malformed)),
        };
        payload.validate()?;
        if payload.kind() != self.item.kind {
            return Err(bound("payload", BoundReason::Malformed));
        }
        count(
            "attempts",
            self.attempts.len(),
            0,
            usize::from(MAX_ATTEMPTS),
        )?;
        count("linked", self.linked.len(), 0, usize::from(MAX_LINKED))
    }
}

no_bounds!(
    MoveQueueItem,
    SetQueueItemOptions,
    CancelQueueItem,
    Stop,
    GetWorkItem,
    AttemptW,
);

wire_body! {
    MoveQueueItem => MOVE_QUEUE_ITEM,
    QueueItemEdited => QUEUE_ITEM_EDITED,
    ReplaceQueueItem => REPLACE_QUEUE_ITEM,
    SetQueueItemOptions => SET_QUEUE_ITEM_OPTIONS,
    CancelQueueItem => CANCEL_QUEUE_ITEM,
    Stop => STOP,
    StopAccepted => STOP_ACCEPTED,
    ListQueue => LIST_QUEUE,
    QueuePage => QUEUE_PAGE,
    GetWorkItem => GET_WORK_ITEM,
    WorkItemDetail => WORK_ITEM_DETAIL,
}
