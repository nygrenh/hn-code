//! Attention feed entries (0x0707, 0x0708; S4 R-08): state-based, persisted
//! per session; a resolution is a transition carrying `resolved`.
use crate::prelude::*;

use id_base::{ApprovalId, ItemId, PlanId, ProjectId, SessionId, SummaryChoiceId, TurnId};
use serde::{Deserialize, Serialize};

use crate::msg::profile::MAX_MODEL;
use crate::msg::subscribe::AttentionCursor;
use crate::types::{
    ApprovalState, Effects, FailureClass, MAX_NAME, MAX_PUSH_ENTRIES, MAX_TITLE, OpenEnum, Page,
    UnixMillis, WireActor,
};
use crate::validate::{BoundReason, bound, list, text};

const MAX_ATTENTION_PREVIEW: usize = 512;

/// Typed `AttentionEntryW.state` (`OpenEnum` tags 0-6).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AttentionState {
    /// Nothing needs attention (tag 0).
    None,
    /// An approval is pending (tag 1).
    AwaitingApproval {
        /// The approval.
        approval_id: ApprovalId,
        /// Number of pending approvals in this episode.
        count: u32,
        /// Tool name, at most 64 bytes.
        tool: String,
        /// Argument preview, at most 512 bytes.
        args_preview: String,
    },
    /// A turn finished (tag 2).
    TurnFinished {
        /// The turn.
        turn_id: TurnId,
    },
    /// A turn failed (tag 3).
    TurnFailed {
        /// The turn.
        turn_id: TurnId,
        /// Failure class.
        class: FailureClass,
    },
    /// An item was interrupted (tag 4).
    Interrupted {
        /// The item.
        item_id: ItemId,
        /// Whether effects may have happened.
        effects: Effects,
    },
    /// A plan waits for an answer (tag 5).
    PlanReady {
        /// The plan.
        plan_id: PlanId,
        /// The latest turn that ended while it waited.
        turn_id: Option<TurnId>,
        /// Its title, 1..200 bytes.
        title: String,
    },
    /// A summary waits until somebody chooses the model that writes it (tag 6).
    AwaitingChoice {
        /// The question.
        choice_id: SummaryChoiceId,
        /// The model that read the conversation last, 1..128 bytes.
        old_model: String,
        /// The model it does not fit, 1..128 bytes.
        new_model: String,
    },
}

impl AttentionState {
    /// Encodes as an `OpenEnum`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Encode`] when postcard fails.
    pub fn to_open(&self) -> Result<OpenEnum, Error> {
        match self {
            Self::None => OpenEnum::pack(0, &()),
            Self::AwaitingApproval {
                approval_id,
                count,
                tool,
                args_preview,
            } => OpenEnum::pack(1, &(approval_id, count, tool, args_preview)),
            Self::TurnFinished { turn_id } => OpenEnum::pack(2, turn_id),
            Self::TurnFailed { turn_id, class } => OpenEnum::pack(3, &(turn_id, class)),
            Self::Interrupted { item_id, effects } => OpenEnum::pack(4, &(item_id, effects)),
            Self::PlanReady {
                plan_id,
                turn_id,
                title,
            } => OpenEnum::pack(5, &(plan_id, turn_id, title)),
            Self::AwaitingChoice {
                choice_id,
                old_model,
                new_model,
            } => OpenEnum::pack(6, &(choice_id, old_model, new_model)),
        }
    }

    /// Decodes an `OpenEnum`; `Ok(None)` for an unknown tag.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidBody`] when a known tag has a malformed body.
    pub fn from_open(open: &OpenEnum) -> Result<Option<Self>, Error> {
        Ok(Some(match open.tag {
            0 => {
                open.unpack::<()>()?;
                Self::None
            }
            1 => {
                let (approval_id, count, tool, args_preview) = open.unpack()?;
                Self::AwaitingApproval {
                    approval_id,
                    count,
                    tool,
                    args_preview,
                }
            }
            2 => Self::TurnFinished {
                turn_id: open.unpack()?,
            },
            3 => {
                let (turn_id, class) = open.unpack()?;
                Self::TurnFailed { turn_id, class }
            }
            4 => {
                let (item_id, effects) = open.unpack()?;
                Self::Interrupted { item_id, effects }
            }
            5 => {
                let (plan_id, turn_id, title) = open.unpack()?;
                Self::PlanReady {
                    plan_id,
                    turn_id,
                    title,
                }
            }
            6 => {
                let (choice_id, old_model, new_model) = open.unpack()?;
                Self::AwaitingChoice {
                    choice_id,
                    old_model,
                    new_model,
                }
            }
            _ => return Ok(None),
        }))
    }
}

impl Validate for AttentionState {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::AwaitingApproval {
                count,
                tool,
                args_preview,
                ..
            } => {
                if *count == 0 {
                    return Err(bound("state.count", BoundReason::OutOfRange));
                }
                text("state.tool", tool, 1, MAX_NAME)?;
                text("state.args_preview", args_preview, 0, MAX_ATTENTION_PREVIEW)
            }
            Self::PlanReady { title, .. } => text("state.title", title, 1, MAX_TITLE),
            Self::AwaitingChoice {
                old_model,
                new_model,
                ..
            } => {
                text("state.old_model", old_model, 1, MAX_MODEL)?;
                text("state.new_model", new_model, 1, MAX_MODEL)
            }
            Self::None
            | Self::TurnFinished { .. }
            | Self::TurnFailed { .. }
            | Self::Interrupted { .. } => Ok(()),
        }
    }
}

/// The approval resolution announced by an attention transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedApprovalW {
    /// The approval.
    pub approval_id: ApprovalId,
    /// How it was resolved.
    pub outcome: ApprovalState,
    /// Resolver.
    pub by: Option<WireActor>,
}

/// One session's attention state at `seq`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttentionEntryW {
    /// Attention sequence.
    pub seq: u64,
    /// The session.
    pub session_id: SessionId,
    /// Its project.
    pub project_id: ProjectId,
    /// Time of the transition.
    pub at_ms: UnixMillis,
    /// State ([`AttentionState`]).
    pub state: OpenEnum,
    /// The approval resolved by this transition.
    pub resolved: Option<ResolvedApprovalW>,
}

impl Validate for AttentionEntryW {
    fn validate(&self) -> Result<(), Error> {
        match AttentionState::from_open(&self.state) {
            Ok(Some(state)) => state.validate(),
            Ok(None) => self.state.validate(),
            Err(_error) => Err(bound("state", BoundReason::Malformed)),
        }
    }
}

/// Attention snapshot page (0x0707).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttentionSnapshotPage {
    /// More pages or last.
    pub page: Page,
    /// Sessions with `attention != none`.
    pub entries: Vec<AttentionEntryW>,
    /// Resume cursor (meaningful on `Last`).
    pub cursor: AttentionCursor,
}

impl Validate for AttentionSnapshotPage {
    fn validate(&self) -> Result<(), Error> {
        list("entries", &self.entries, 0, MAX_PUSH_ENTRIES)
    }
}

/// Attention transitions (0x0708).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttentionChanges {
    /// Entries in `seq` order.
    pub entries: Vec<AttentionEntryW>,
}

impl Validate for AttentionChanges {
    fn validate(&self) -> Result<(), Error> {
        list("entries", &self.entries, 1, MAX_PUSH_ENTRIES)
    }
}

no_bounds!(ResolvedApprovalW);

wire_body! {
    AttentionSnapshotPage => ATTENTION_SNAPSHOT_PAGE,
    AttentionChanges => ATTENTION_CHANGES,
}
