//! Turn and transcript kinds.
use crate::prelude::*;

use std::fmt;

use event_records::{
    self as records, AttachmentRef, BlockAbortReason, BlockKind, BoundedText, BoundedVec, Content,
    DiffSummary, FinishReason, ModelCallStatus, ReplayContent, ReplyCut, Usage,
};
use id_base::{BlockId, ContextRootId, ItemId, MessageId, PlanId, ProfileId, TurnId};
use work_queue::{Effects, FailureClass, InterruptReason, Mode};

use crate::{
    ContextStart,
    convert::{
        class_from_record, class_to_record, effects_from_record, effects_to_record,
        hold_from_record, hold_to_record, mode_from_record, mode_to_record, reason_from_record,
        reason_to_record,
    },
    event::empty_ext,
};

/// Why a turn exists, relative to the turn it replaces.
///
/// One type for `origin`, `supersedes_turn_id` and `retry_of_item`, so that origin
/// new ⇔ no supersedes holds by construction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnLineage {
    /// A plain turn.
    New,
    /// Regenerates a turn.
    Regenerate {
        /// The superseded turn.
        supersedes: TurnId,
    },
    /// Edits a turn's message.
    Edit {
        /// The superseded turn.
        supersedes: TurnId,
    },
    /// Retries a failed, stopped or interrupted item's turn.
    Retry {
        /// The superseded turn.
        supersedes: TurnId,
        /// The retried item.
        retry_of_item: ItemId,
    },
}

impl TurnLineage {
    /// Returns the superseded turn.
    pub const fn supersedes(self) -> Option<TurnId> {
        match self {
            Self::New => None,
            Self::Regenerate { supersedes }
            | Self::Edit { supersedes }
            | Self::Retry { supersedes, .. } => Some(supersedes),
        }
    }
}

/// A turn began.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnStarted {
    /// The turn.
    pub turn_id: TurnId,
    /// Its work item.
    pub item_id: ItemId,
    /// The parent; `None` for a root.
    pub parent_turn_id: Option<TurnId>,
    /// Why it exists.
    pub lineage: TurnLineage,
    /// The resolved profile; `None` fails the turn `no_profile` in the same commit.
    pub profile_id: Option<ProfileId>,
    /// The resolved provider kind.
    pub provider_kind: BoundedText<32>,
    /// The resolved model.
    pub model: BoundedText<128>,
    /// The resolved mode.
    pub mode: Mode,
    /// What its first request starts from.
    pub start: ContextStart,
    /// The accepted plan it carries out.
    pub plan_id: Option<PlanId>,
}

impl TryFrom<records::TurnStarted> for TurnStarted {
    type Error = Error;

    fn try_from(body: records::TurnStarted) -> Result<Self, Error> {
        let lineage = lineage_from_body(&body)?;
        Ok(Self {
            turn_id: body.turn_id,
            item_id: body.item_id,
            parent_turn_id: body.parent_turn_id,
            lineage,
            profile_id: body.profile_id,
            provider_kind: body.provider_kind,
            model: body.model,
            mode: mode_from_record(body.mode)?,
            start: ContextStart {
                root: body.context_root_id,
                hold: hold_from_record(body.auto_hold)?,
            },
            plan_id: body.plan_id,
        })
    }
}

fn lineage_from_body(body: &records::TurnStarted) -> Result<TurnLineage, Error> {
    use records::TurnOrigin as Origin;
    let invalid = |field, message| session_err!(InvalidEvent { field }, message);
    match (body.origin, body.supersedes_turn_id, body.retry_of_item) {
        (Origin::New, None, None) => Ok(TurnLineage::New),
        (Origin::Regenerate, Some(supersedes), None) => Ok(TurnLineage::Regenerate { supersedes }),
        (Origin::Edit, Some(supersedes), None) => Ok(TurnLineage::Edit { supersedes }),
        (Origin::Retry, Some(supersedes), Some(retry_of_item)) => Ok(TurnLineage::Retry {
            supersedes,
            retry_of_item,
        }),
        (Origin::Unknown(_), ..) => Err(invalid("origin", "unknown turn origin")),
        (Origin::Retry, _, None)
        | (Origin::New | Origin::Regenerate | Origin::Edit, _, Some(_)) => {
            Err(invalid("retry_of_item", "retry link and origin disagree"))
        }
        _ => Err(invalid(
            "supersedes_turn_id",
            "origin new holds exactly when nothing is superseded",
        )),
    }
}

impl TryFrom<TurnStarted> for records::TurnStarted {
    type Error = Error;

    fn try_from(event: TurnStarted) -> Result<Self, Error> {
        let (origin, retry_of_item) = match event.lineage {
            TurnLineage::New => (records::TurnOrigin::New, None),
            TurnLineage::Regenerate { .. } => (records::TurnOrigin::Regenerate, None),
            TurnLineage::Edit { .. } => (records::TurnOrigin::Edit, None),
            TurnLineage::Retry { retry_of_item, .. } => {
                (records::TurnOrigin::Retry, Some(retry_of_item))
            }
        };
        Ok(Self {
            turn_id: event.turn_id,
            item_id: event.item_id,
            parent_turn_id: event.parent_turn_id,
            supersedes_turn_id: event.lineage.supersedes(),
            origin,
            retry_of_item,
            profile_id: event.profile_id,
            provider_kind: event.provider_kind,
            model: event.model,
            mode: mode_to_record(event.mode),
            context_root_id: event.start.root,
            auto_hold: hold_to_record(event.start.hold),
            plan_id: event.plan_id,
            ext: empty_ext(),
        })
    }
}

/// How a turn ended. One type, so class ⇔ failed and effects ⇔ interrupted hold.
#[derive(Clone, Eq, PartialEq)]
pub enum TurnEnd {
    /// Finished normally.
    Completed,
    /// Ended by a Stop.
    Stopped {
        /// The Stop record.
        stop_item_id: Option<ItemId>,
        /// Whether world-changing work started during the turn.
        effects: Effects,
    },
    /// Failed.
    Failed {
        /// The class.
        class: FailureClass,
        /// Whether world-changing work started during the turn.
        effects: Effects,
        /// A sanitised message without provider secrets.
        message: Option<BoundedText<1024>>,
        /// The provider's own error text: untrusted, shown only as a quote.
        detail: Option<BoundedText<512>>,
    },
    /// Ended by a crash or shutdown.
    Interrupted {
        /// Whether effects may have happened.
        effects: Effects,
        /// Why.
        reason: InterruptReason,
    },
    /// The last reply was cut off. Everything the turn started has finished.
    CutOff {
        /// What cut it.
        cut: ReplyCut,
    },
}

impl TurnEnd {
    /// Returns the class a failed or cut-off turn's queue item fails with.
    pub const fn item_failure(&self) -> Option<FailureClass> {
        match self {
            Self::Failed { class, .. } => Some(*class),
            Self::CutOff { cut } => Some(match cut {
                ReplyCut::OutputLimit { .. } => FailureClass::OutputLimit,
                ReplyCut::ContentFilter => FailureClass::ContentFilter,
            }),
            Self::Completed | Self::Stopped { .. } | Self::Interrupted { .. } => None,
        }
    }

    /// Returns effect evidence for an unsuccessful turn.
    pub const fn ending_effects(&self) -> Option<Effects> {
        match self {
            Self::Completed | Self::CutOff { .. } => None,
            Self::Stopped { effects, .. }
            | Self::Failed { effects, .. }
            | Self::Interrupted { effects, .. } => Some(*effects),
        }
    }
}

impl fmt::Debug for TurnEnd {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Completed => formatter.write_str("Completed"),
            Self::Stopped {
                stop_item_id,
                effects,
            } => formatter
                .debug_struct("Stopped")
                .field("stop_item_id", stop_item_id)
                .field("effects", effects)
                .finish(),
            Self::Failed { class, effects, .. } => formatter
                .debug_struct("Failed")
                .field("class", class)
                .field("effects", effects)
                .finish_non_exhaustive(),
            Self::Interrupted { effects, reason } => formatter
                .debug_struct("Interrupted")
                .field("effects", effects)
                .field("reason", reason)
                .finish(),
            Self::CutOff { cut } => formatter.debug_struct("CutOff").field("cut", cut).finish(),
        }
    }
}

/// A turn ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnFinished {
    /// The turn.
    pub turn_id: TurnId,
    /// How it ended.
    pub end: TurnEnd,
    /// Whether draining was cut short by the drain deadline.
    pub cleanup_incomplete: bool,
    /// Completed rounds.
    pub rounds: u32,
    /// Total usage.
    pub usage: Usage,
    /// Active time, excluding approval waits.
    pub active_ms: u64,
    /// Wall time.
    pub wall_ms: u64,
    /// Files changed in the project folder; `None` when the turn wrote nothing.
    pub changes: Option<DiffSummary>,
}

impl TryFrom<records::TurnFinished> for TurnFinished {
    type Error = Error;

    fn try_from(body: records::TurnFinished) -> Result<Self, Error> {
        let end = end_from_body(&body)?;
        Ok(Self {
            turn_id: body.turn_id,
            end,
            cleanup_incomplete: body.cleanup_incomplete,
            rounds: body.rounds,
            usage: body.usage,
            active_ms: body.active_ms,
            wall_ms: body.wall_ms,
            changes: body.changes,
        })
    }
}

fn end_from_body(body: &records::TurnFinished) -> Result<TurnEnd, Error> {
    use records::TurnOutcome as Outcome;
    let invalid = |field, message| session_err!(InvalidEvent { field }, message);
    if body.failure_class.is_some() != (body.outcome == Outcome::Failed) {
        return Err(invalid("failure_class", "class is set exactly when failed"));
    }
    if body.cut.is_some() != (body.outcome == Outcome::CutOff) {
        return Err(invalid("cut", "a cut is set exactly when cut off"));
    }
    let interrupted = body.outcome == Outcome::Interrupted;
    let settled = matches!(body.outcome, Outcome::Completed | Outcome::CutOff);
    if body.effects.is_some() == settled || body.interrupt_reason.is_some() != interrupted {
        return Err(invalid(
            "effects",
            "effect evidence is required for unsuccessful turns and reason for interruption",
        ));
    }
    if body.stop_item_id.is_some() && body.outcome != Outcome::Stopped {
        return Err(invalid("stop_item_id", "only a stopped turn names a stop"));
    }
    if body.message.is_some() && body.outcome != Outcome::Failed {
        return Err(invalid("message", "only a failed turn has a message"));
    }
    if body.provider_detail.is_some() && body.outcome != Outcome::Failed {
        return Err(invalid(
            "provider_detail",
            "only a failed turn has a provider detail",
        ));
    }
    if let Some(cut) = body.cut {
        return Ok(TurnEnd::CutOff { cut });
    }
    match (
        body.outcome,
        body.failure_class,
        body.effects,
        body.interrupt_reason,
    ) {
        (Outcome::Completed, ..) => Ok(TurnEnd::Completed),
        (Outcome::Stopped, _, Some(effects), _) => Ok(TurnEnd::Stopped {
            stop_item_id: body.stop_item_id,
            effects: effects_from_record(effects)?,
        }),
        (Outcome::Failed, Some(class), Some(effects), _) => Ok(TurnEnd::Failed {
            effects: effects_from_record(effects)?,
            class: class_from_record(class)?,
            message: body.message.clone(),
            detail: body.provider_detail.clone(),
        }),
        (Outcome::Interrupted, _, Some(effects), Some(reason)) => Ok(TurnEnd::Interrupted {
            effects: effects_from_record(effects)?,
            reason: reason_from_record(reason)?,
        }),
        _ => Err(invalid("outcome", "unknown turn outcome")),
    }
}

impl TryFrom<TurnFinished> for records::TurnFinished {
    type Error = Error;

    fn try_from(event: TurnFinished) -> Result<Self, Error> {
        let mut body = Self {
            turn_id: event.turn_id,
            outcome: records::TurnOutcome::Completed,
            cut: None,
            failure_class: None,
            message: None,
            provider_detail: None,
            stop_item_id: None,
            effects: None,
            interrupt_reason: None,
            cleanup_incomplete: event.cleanup_incomplete,
            rounds: event.rounds,
            usage: event.usage,
            active_ms: event.active_ms,
            wall_ms: event.wall_ms,
            changes: event.changes,
            ext: empty_ext(),
        };
        match event.end {
            TurnEnd::Completed => {}
            TurnEnd::Stopped {
                stop_item_id,
                effects,
            } => {
                body.outcome = records::TurnOutcome::Stopped;
                body.stop_item_id = stop_item_id;
                body.effects = Some(effects_to_record(effects));
            }
            TurnEnd::Failed {
                class,
                effects,
                message,
                detail,
            } => {
                body.outcome = records::TurnOutcome::Failed;
                body.failure_class = Some(class_to_record(class));
                body.effects = Some(effects_to_record(effects));
                body.message = message;
                body.provider_detail = detail;
            }
            TurnEnd::Interrupted { effects, reason } => {
                body.outcome = records::TurnOutcome::Interrupted;
                body.effects = Some(effects_to_record(effects));
                body.interrupt_reason = Some(reason_to_record(reason));
            }
            TurnEnd::CutOff { cut } => {
                body.outcome = records::TurnOutcome::CutOff;
                body.cut = Some(cut);
            }
        }
        Ok(body)
    }
}

mirror_event!(
    /// The user message that opened a turn.
    UserMessage {
        /// The turn.
        turn_id: TurnId,
        /// The message.
        message_id: MessageId,
        /// The content.
        content: Content,
        /// The attachments.
        attachments: BoundedVec<AttachmentRef, 16>,
    }
);
debug_fields!(UserMessage: turn_id, message_id);

mirror_event!(
    /// A queued steer delivered into a running turn.
    SteerDelivered {
        /// The turn.
        turn_id: TurnId,
        /// The steer item.
        item_id: ItemId,
        /// The message.
        message_id: MessageId,
        /// The round it precedes.
        before_round: u32,
        /// The content.
        content: Content,
        /// The attachments.
        attachments: BoundedVec<AttachmentRef, 16>,
    }
);
debug_fields!(SteerDelivered: turn_id, item_id, message_id, before_round);

mirror_event!(
    /// A model call began.
    ModelCallStarted {
        /// The turn.
        turn_id: TurnId,
        /// The round.
        round: u32,
        /// The profile.
        profile_id: ProfileId,
        /// The model.
        model: BoundedText<128>,
        /// The context root the request was built from.
        context_root_id: Option<ContextRootId>,
        /// The assembled context size.
        context_bytes: u64,
        /// The turns in the context.
        context_turns: u32,
    }
);
debug_fields!(ModelCallStarted: turn_id, round, profile_id, context_root_id, context_bytes, context_turns);

/// A model call ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelCallCompleted {
    /// The turn.
    pub turn_id: TurnId,
    /// The round.
    pub round: u32,
    /// The status.
    pub status: ModelCallStatus,
    /// The provider's finish reason.
    pub finish_reason: Option<FinishReason>,
    /// Representable tool intents produced by a ToolUse model call.
    pub intent_count: u32,
    /// The failure class.
    pub error_class: Option<FailureClass>,
    /// The usage.
    pub usage: Usage,
    /// The latency.
    pub latency_ms: u64,
    /// The time to the first stream event.
    pub first_event_ms: Option<u64>,
    /// The model the provider served, when reported.
    pub served_model: Option<BoundedText<128>>,
    /// The upstream provider that served the call, when reported.
    pub served_provider: Option<BoundedText<64>>,
    /// Opaque reasoning state to replay into the next round.
    pub replay: Option<ReplayContent>,
}

impl TryFrom<records::ModelCallCompleted> for ModelCallCompleted {
    type Error = Error;

    fn try_from(body: records::ModelCallCompleted) -> Result<Self, Error> {
        Ok(Self {
            turn_id: body.turn_id,
            round: body.round,
            status: body.status,
            finish_reason: body.finish_reason,
            intent_count: body.intent_count,
            error_class: body.error_class.map(class_from_record).transpose()?,
            usage: body.usage,
            latency_ms: body.latency_ms,
            first_event_ms: body.first_event_ms,
            served_model: body.served_model,
            served_provider: body.served_provider,
            replay: body.replay,
        })
    }
}

impl TryFrom<ModelCallCompleted> for records::ModelCallCompleted {
    type Error = Error;

    fn try_from(event: ModelCallCompleted) -> Result<Self, Error> {
        Ok(Self {
            turn_id: event.turn_id,
            round: event.round,
            status: event.status,
            finish_reason: event.finish_reason,
            intent_count: event.intent_count,
            error_class: event.error_class.map(class_to_record),
            usage: event.usage,
            latency_ms: event.latency_ms,
            first_event_ms: event.first_event_ms,
            served_model: event.served_model,
            served_provider: event.served_provider,
            replay: event.replay,
            ext: empty_ext(),
        })
    }
}

mirror_event!(
    /// The admitted prefix of a ToolUse round has closed.
    RoundAdmissionClosed {
        turn_id: TurnId,
        round: u32,
        admission: records::RoundAdmission,
    }
);
debug_fields!(RoundAdmissionClosed: turn_id, round, admission);

mirror_event!(
    /// A streamed block opened.
    BlockStarted {
        /// The turn.
        turn_id: TurnId,
        /// The block.
        block_id: BlockId,
        /// The round.
        round: u32,
        /// The ordinal within the turn.
        ordinal: u32,
        /// The kind.
        kind: BlockKind,
    }
);
debug_fields!(BlockStarted: turn_id, block_id, round, ordinal, kind);

mirror_event!(
    /// A streamed block completed.
    BlockCompleted {
        /// The turn.
        turn_id: TurnId,
        /// The block.
        block_id: BlockId,
        /// The content.
        content: Content,
        /// Whether a Stop cut it short.
        partial: bool,
    }
);
debug_fields!(BlockCompleted: turn_id, block_id, partial);

mirror_event!(
    /// A streamed block was aborted.
    BlockAborted {
        /// The turn.
        turn_id: TurnId,
        /// The block.
        block_id: BlockId,
        /// Why.
        reason: BlockAbortReason,
    }
);
debug_fields!(BlockAborted: turn_id, block_id, reason);
