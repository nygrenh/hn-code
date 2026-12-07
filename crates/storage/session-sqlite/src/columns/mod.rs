//! Conversions between SQL columns and domain values (S3-3 §0).
use crate::prelude::*;

use std::str::FromStr;

use error_base::HnCodeError;
use event_records::{
    self as records, BlockKind, BoundedText, FinishReason, GitRev, ModelCallStatus, ToolStatus,
    Usage, WorkspaceAction, re_exports::PicoUsd,
};
use id_base::DeviceId;
use records::EventSeq;
use work_queue::{Actor, StateKind};

use crate::error::{corrupt, invalid};

pub(crate) use content::{
    ArgsColumns, ContentColumns, DiffColumns, JoinedBlob, ReplayColumns, args_from, content_from,
    diff_from, replay_from,
};

mod content;

/// Generates the one text mapping of an open code column; a code this build does not
/// know has no text, so it can neither be written nor rebuilt.
macro_rules! code_text {
    ($to:ident, $from:ident, $ty:ty, $entity:expr, $detail:literal, { $($variant:path => $text:literal),+ $(,)? }) => {
        #[track_caller]
        pub(crate) fn $to(value: $ty) -> StoreResult<&'static str> {
            match value {
                $($variant => Ok($text),)+
                _ => Err(corrupt($entity, $detail)),
            }
        }

        #[track_caller]
        pub(crate) fn $from(text: &str) -> StoreResult<$ty> {
            match text {
                $($text => Ok($variant),)+
                _ => Err(corrupt($entity, $detail)),
            }
        }
    };
}

code_text!(block_kind_text, block_kind_from, BlockKind, SessionEntity::Block, "kind", {
    BlockKind::Text => "text",
    BlockKind::Thinking => "thinking",
});
code_text!(call_status_text, call_status_from, ModelCallStatus, SessionEntity::Turn, "status", {
    ModelCallStatus::Ok => "ok",
    ModelCallStatus::Error => "error",
    ModelCallStatus::TimedOut => "timed_out",
    ModelCallStatus::Cancelled => "cancelled",
    ModelCallStatus::Interrupted => "interrupted",
});
code_text!(finish_text, finish_from, FinishReason, SessionEntity::Turn, "finish_reason", {
    FinishReason::EndTurn => "end_turn",
    FinishReason::ToolUse => "tool_use",
    FinishReason::MaxTokens => "max_tokens",
    FinishReason::ContentFilter => "content_filter",
    FinishReason::Other => "other",
});
code_text!(tool_status_text, tool_status_from, ToolStatus, SessionEntity::ToolCall, "status", {
    ToolStatus::Ok => "ok",
    ToolStatus::Error => "error",
    ToolStatus::TimedOut => "timed_out",
    ToolStatus::Cancelled => "cancelled",
    ToolStatus::Interrupted => "interrupted",
    ToolStatus::NotPermitted => "not_permitted",
    ToolStatus::Denied => "denied",
    ToolStatus::ApprovalTimedOut => "approval_timed_out",
    ToolStatus::WorkspaceBusy => "workspace_busy",
    ToolStatus::ResourceBusy => "resource_busy",
});
code_text!(action_text, action_from, WorkspaceAction, SessionEntity::Workspace, "action", {
    WorkspaceAction::Execute => "execute",
    WorkspaceAction::Commit => "commit",
    WorkspaceAction::Apply => "apply",
});
/// Reads a `stop_targets` state as its stored code.
#[track_caller]
pub(crate) fn stored_state_from(text: &str) -> StoreResult<records::ItemState> {
    let entity = SessionEntity::WorkItem;
    Ok(match text_from::<StateKind>(text, entity, "stop_target")? {
        StateKind::Queued => records::ItemState::Queued,
        StateKind::Running => records::ItemState::Running,
        StateKind::Stopping => records::ItemState::Stopping,
        StateKind::Succeeded => records::ItemState::Succeeded,
        StateKind::Failed => records::ItemState::Failed,
        StateKind::Stopped => records::ItemState::Stopped,
        StateKind::Interrupted => records::ItemState::Interrupted,
        StateKind::Cancelled => records::ItemState::Cancelled,
        StateKind::Delivered => records::ItemState::Delivered,
    })
}

/// The `ACTOR(p)` columns.
pub(crate) struct ActorColumns {
    /// `p_device`.
    pub(crate) device: Option<Vec<u8>>,
    /// `p_kind`.
    pub(crate) kind: Option<&'static str>,
}

impl From<Option<Actor>> for ActorColumns {
    fn from(actor: Option<Actor>) -> Self {
        match actor {
            None => Self {
                device: None,
                kind: None,
            },
            Some(Actor::Master) => Self {
                device: None,
                kind: Some("master"),
            },
            Some(Actor::Device(device)) => Self {
                device: Some(device.as_bytes().to_vec()),
                kind: Some("device"),
            },
        }
    }
}

impl From<Actor> for ActorColumns {
    fn from(actor: Actor) -> Self {
        Self::from(Some(actor))
    }
}

impl From<records::Actor> for ActorColumns {
    fn from(actor: records::Actor) -> Self {
        Self::from(match actor {
            records::Actor::Master => Actor::Master,
            records::Actor::Device(device) => Actor::Device(device),
        })
    }
}

/// Reads `ACTOR(p) NOT NULL` columns.
#[track_caller]
pub(crate) fn actor_from(
    kind: &str,
    device: Option<&[u8]>,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<Actor> {
    match (kind, device) {
        ("master", None) => Ok(Actor::Master),
        ("device", Some(device)) => Ok(Actor::Device(bytes_from::<DeviceId>(
            device, entity, detail,
        )?)),
        _ => Err(corrupt(entity, detail)),
    }
}

/// Reads nullable `ACTOR(p)` columns.
#[track_caller]
pub(crate) fn optional_actor_from(
    kind: Option<&str>,
    device: Option<&[u8]>,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<Option<Actor>> {
    match kind {
        Some(kind) => actor_from(kind, device, entity, detail).map(Some),
        None if device.is_none() => Ok(None),
        None => Err(corrupt(entity, detail)),
    }
}

/// Reads a fixed-size id or digest from a blob.
#[track_caller]
pub(crate) fn bytes_from<T>(
    value: &[u8],
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<T>
where
    T: for<'a> TryFrom<&'a [u8]>,
{
    T::try_from(value).map_err(|_invalid| corrupt(entity, detail))
}

/// Reads an optional fixed-size id or digest from a blob.
#[track_caller]
pub(crate) fn optional_bytes_from<T>(
    value: Option<&[u8]>,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<Option<T>>
where
    T: for<'a> TryFrom<&'a [u8]>,
{
    value
        .map(|value| bytes_from(value, entity, detail))
        .transpose()
}

/// Copies an id or digest into a column value.
pub(crate) fn blob<const N: usize>(value: &impl AsRef<[u8; N]>) -> Vec<u8> {
    value.as_ref().to_vec()
}

/// Copies an optional id or digest into a column value.
pub(crate) fn optional_blob<const N: usize>(
    value: Option<&impl AsRef<[u8; N]>>,
) -> Option<Vec<u8>> {
    value.map(|value| value.as_ref().to_vec())
}

/// Reads an integer column into a narrower type.
#[track_caller]
pub(crate) fn int_from<T: TryFrom<i64>>(
    value: i64,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<T> {
    T::try_from(value).map_err(|_range| corrupt(entity, detail))
}

/// Reads an optional integer column into a narrower type.
#[track_caller]
pub(crate) fn optional_int_from<T: TryFrom<i64>>(
    value: Option<i64>,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<Option<T>> {
    value
        .map(|value| int_from(value, entity, detail))
        .transpose()
}

/// Converts an unsigned count to its column.
#[track_caller]
pub(crate) fn int(value: u64, field: &'static str) -> StoreResult<i64> {
    i64::try_from(value).map_err(|_range| invalid(field))
}

/// Converts an optional unsigned count to its column.
#[track_caller]
pub(crate) fn optional_int(value: Option<u64>, field: &'static str) -> StoreResult<Option<i64>> {
    value.map(|value| int(value, field)).transpose()
}

/// Converts a sequence to its column.
#[track_caller]
pub(crate) fn seq(value: EventSeq) -> StoreResult<i64> {
    int(value.get(), "seq")
}

/// Converts an optional sequence to its column.
#[track_caller]
pub(crate) fn optional_seq(value: Option<EventSeq>) -> StoreResult<Option<i64>> {
    value.map(seq).transpose()
}

/// Reads a sequence column.
#[track_caller]
pub(crate) fn seq_from(
    value: i64,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<EventSeq> {
    let value: u64 = int_from(value, entity, detail)?;
    EventSeq::new(value).stored(entity, detail)
}

/// Reads an optional sequence column.
#[track_caller]
pub(crate) fn optional_seq_from(
    value: Option<i64>,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<Option<EventSeq>> {
    value
        .map(|value| seq_from(value, entity, detail))
        .transpose()
}

/// Reads a `*_at` column.
#[track_caller]
pub(crate) fn time_from(
    millis: i64,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<Timestamp> {
    Timestamp::from_unix_millis(millis).stored(entity, detail)
}

/// Reads a nullable `*_at` column.
#[track_caller]
pub(crate) fn optional_time_from(
    millis: Option<i64>,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<Option<Timestamp>> {
    millis
        .map(|millis| time_from(millis, entity, detail))
        .transpose()
}

/// Reads a `0`/`1` column.
#[track_caller]
pub(crate) fn flag_from(
    value: i64,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<bool> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(corrupt(entity, detail)),
    }
}

/// Parses a closed enum's frozen text.
#[track_caller]
pub(crate) fn text_from<T>(
    text: &str,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<T>
where
    T: FromStr,
    T::Err: HnCodeError,
{
    text.parse::<T>().stored(entity, detail)
}

/// Parses an optional closed enum's frozen text.
#[track_caller]
pub(crate) fn optional_text_from<T>(
    text: Option<&str>,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<Option<T>>
where
    T: FromStr,
    T::Err: HnCodeError,
{
    text.map(|text| text_from(text, entity, detail)).transpose()
}

/// Reads a bounded text column.
#[track_caller]
pub(crate) fn bounded<const N: usize>(
    text: String,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<BoundedText<N>> {
    BoundedText::new(text).stored(entity, detail)
}

/// Reads an optional bounded text column.
#[track_caller]
pub(crate) fn optional_bounded<const N: usize>(
    text: Option<String>,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<Option<BoundedText<N>>> {
    text.map(|text| bounded(text, entity, detail)).transpose()
}

/// Reads an optional revision column.
#[track_caller]
pub(crate) fn optional_rev(
    text: Option<String>,
    entity: SessionEntity,
    detail: &'static str,
) -> StoreResult<Option<GitRev>> {
    text.map(|text| GitRev::new(text).stored(entity, detail))
        .transpose()
}

/// The `usage_*` columns.
#[derive(Clone, Copy)]
pub(crate) struct UsageColumns {
    pub(crate) input: i64,
    pub(crate) output: i64,
    pub(crate) reasoning: i64,
    pub(crate) cache_read: i64,
    pub(crate) cache_write: i64,
    pub(crate) cost: Option<i64>,
    pub(crate) upstream_cost: Option<i64>,
}

impl TryFrom<Usage> for UsageColumns {
    type Error = session::Error;

    fn try_from(usage: Usage) -> StoreResult<Self> {
        let cost = |cost: Option<PicoUsd>, field| optional_int(cost.map(PicoUsd::as_pico), field);
        Ok(Self {
            input: int(usage.input, "usage_input")?,
            output: int(usage.output, "usage_output")?,
            reasoning: int(usage.reasoning, "usage_reasoning")?,
            cache_read: int(usage.cache_read, "usage_cache_read")?,
            cache_write: int(usage.cache_write, "usage_cache_write")?,
            cost: cost(usage.cost, "usage_cost")?,
            upstream_cost: cost(usage.upstream_cost, "usage_upstream_cost")?,
        })
    }
}

impl UsageColumns {
    /// Reads the columns back.
    pub(crate) fn into_usage(self, entity: SessionEntity) -> StoreResult<Usage> {
        let cost = |cost: Option<i64>, detail| {
            optional_int_from::<u64>(cost, entity, detail).map(|cost| cost.map(PicoUsd::from_pico))
        };
        Ok(Usage {
            input: int_from(self.input, entity, "usage_input")?,
            output: int_from(self.output, entity, "usage_output")?,
            reasoning: int_from(self.reasoning, entity, "usage_reasoning")?,
            cache_read: int_from(self.cache_read, entity, "usage_cache_read")?,
            cache_write: int_from(self.cache_write, entity, "usage_cache_write")?,
            cost: cost(self.cost, "usage_cost")?,
            upstream_cost: cost(self.upstream_cost, "usage_upstream_cost")?,
        })
    }
}
