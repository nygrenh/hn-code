//! Typed `precondition_failed.current` (`OpenEnum` tags 1-25).
use crate::prelude::*;

use id_base::ProjectId;

use crate::types::{
    ApprovalState, EnvironmentProblemW, ItemStateW, OpenEnum, PlanOutcome, SessionStatus,
    SummaryWriterCode, WireActor, WithdrawnReasonCode,
};

/// What the server state was when a precondition failed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PreconditionCurrent {
    /// Current revision (tag 1).
    Revision(u32),
    /// Current item state (tag 2).
    ItemState(ItemStateW),
    /// The approval was already resolved (tag 3).
    ApprovalResolved {
        /// How it was resolved.
        outcome: ApprovalState,
        /// Who resolved it.
        by: Option<WireActor>,
    },
    /// The session is busy (tag 4).
    SessionBusy(SessionStatus),
    /// The session is archived (tag 5).
    Archived,
    /// Used by this many sessions (tag 6).
    InUse(u32),
    /// The last device cannot be revoked remotely (tag 7).
    LastDevice,
    /// Bytes received so far (tag 8).
    UploadOffset(u64),
    /// The repo is already registered (tag 9).
    AlreadyRegistered(ProjectId),
    /// The move target is in another lane (tag 10).
    LaneMismatch,
    /// The name is taken (tag 11).
    NameTaken,
    /// The invite was used or expired (tag 12).
    InviteConsumed,
    /// Active sessions remain (tag 13).
    ActiveSessions(u32),
    /// The upload is incomplete (tag 14).
    Incomplete,
    /// The project is archived (tag 15).
    ProjectArchived,
    /// An environment capture runs (tag 16).
    CaptureRunning,
    /// The environment cannot be used (tag 17).
    Environment(EnvironmentProblemW),
    /// The plan was already decided (tag 18).
    PlanDecided {
        /// What was decided.
        outcome: PlanOutcome,
        /// Who decided, when that is still known.
        by: Option<WireActor>,
    },
    /// A newer plan replaced this one (tag 19).
    PlanSuperseded,
    /// The active leaf is another one (tag 20).
    LeafMoved,
    /// A turn is running (tag 21).
    TurnRunning,
    /// Other work waits in the turn lane (tag 22).
    LaneNotEmpty,
    /// The file is not the version that was being read (tag 23).
    FileChanged,
    /// Somebody already chose who writes the summary (tag 24).
    SummaryChoiceAnswered {
        /// The answer that holds.
        writer: SummaryWriterCode,
        /// Who chose.
        by: WireActor,
    },
    /// The question ended without an answer (tag 25).
    SummaryChoiceWithdrawn(WithdrawnReasonCode),
}

impl Validate for PreconditionCurrent {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::ItemState(state) => state.validate(),
            Self::Revision(_)
            | Self::ApprovalResolved { .. }
            | Self::SessionBusy(_)
            | Self::Archived
            | Self::InUse(_)
            | Self::LastDevice
            | Self::UploadOffset(_)
            | Self::AlreadyRegistered(_)
            | Self::LaneMismatch
            | Self::NameTaken
            | Self::InviteConsumed
            | Self::ActiveSessions(_)
            | Self::Incomplete
            | Self::ProjectArchived
            | Self::CaptureRunning
            | Self::Environment(_)
            | Self::PlanDecided { .. }
            | Self::PlanSuperseded
            | Self::LeafMoved
            | Self::TurnRunning
            | Self::LaneNotEmpty
            | Self::FileChanged
            | Self::SummaryChoiceAnswered { .. }
            | Self::SummaryChoiceWithdrawn(_) => Ok(()),
        }
    }
}

impl PreconditionCurrent {
    /// Encodes as an `OpenEnum`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Encode`] when postcard fails, which these shapes do not.
    pub fn to_open(&self) -> Result<OpenEnum, Error> {
        match self {
            Self::Revision(value) => OpenEnum::pack(1, value),
            Self::ItemState(state) => OpenEnum::pack(2, state),
            Self::ApprovalResolved { outcome, by } => OpenEnum::pack(3, &(outcome, by)),
            Self::SessionBusy(status) => OpenEnum::pack(4, status),
            Self::Archived => OpenEnum::pack(5, &()),
            Self::InUse(count) => OpenEnum::pack(6, count),
            Self::LastDevice => OpenEnum::pack(7, &()),
            Self::UploadOffset(offset) => OpenEnum::pack(8, offset),
            Self::AlreadyRegistered(project) => OpenEnum::pack(9, project),
            Self::LaneMismatch => OpenEnum::pack(10, &()),
            Self::NameTaken => OpenEnum::pack(11, &()),
            Self::InviteConsumed => OpenEnum::pack(12, &()),
            Self::ActiveSessions(count) => OpenEnum::pack(13, count),
            Self::Incomplete => OpenEnum::pack(14, &()),
            Self::ProjectArchived => OpenEnum::pack(15, &()),
            Self::CaptureRunning => OpenEnum::pack(16, &()),
            Self::Environment(problem) => OpenEnum::pack(17, problem),
            Self::PlanDecided { outcome, by } => OpenEnum::pack(18, &(outcome, by)),
            Self::PlanSuperseded => OpenEnum::pack(19, &()),
            Self::LeafMoved => OpenEnum::pack(20, &()),
            Self::TurnRunning => OpenEnum::pack(21, &()),
            Self::LaneNotEmpty => OpenEnum::pack(22, &()),
            Self::FileChanged => OpenEnum::pack(23, &()),
            Self::SummaryChoiceAnswered { writer, by } => OpenEnum::pack(24, &(writer, by)),
            Self::SummaryChoiceWithdrawn(reason) => OpenEnum::pack(25, reason),
        }
    }

    /// Decodes an `OpenEnum`; `Ok(None)` for an unknown tag.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidBody`] when a known tag has a malformed body.
    pub fn from_open(open: &OpenEnum) -> Result<Option<Self>, Error> {
        Ok(Some(match open.tag {
            1 => Self::Revision(open.unpack()?),
            2 => Self::ItemState(open.unpack()?),
            3 => {
                let (outcome, by) = open.unpack()?;
                Self::ApprovalResolved { outcome, by }
            }
            4 => Self::SessionBusy(open.unpack()?),
            5 => unit(open, Self::Archived)?,
            6 => Self::InUse(open.unpack()?),
            7 => unit(open, Self::LastDevice)?,
            8 => Self::UploadOffset(open.unpack()?),
            9 => Self::AlreadyRegistered(open.unpack()?),
            10 => unit(open, Self::LaneMismatch)?,
            11 => unit(open, Self::NameTaken)?,
            12 => unit(open, Self::InviteConsumed)?,
            13 => Self::ActiveSessions(open.unpack()?),
            14 => unit(open, Self::Incomplete)?,
            15 => unit(open, Self::ProjectArchived)?,
            16 => unit(open, Self::CaptureRunning)?,
            17 => Self::Environment(open.unpack()?),
            18 => {
                let (outcome, by) = open.unpack()?;
                Self::PlanDecided { outcome, by }
            }
            19 => unit(open, Self::PlanSuperseded)?,
            20 => unit(open, Self::LeafMoved)?,
            21 => unit(open, Self::TurnRunning)?,
            22 => unit(open, Self::LaneNotEmpty)?,
            23 => unit(open, Self::FileChanged)?,
            24 => {
                let (writer, by) = open.unpack()?;
                Self::SummaryChoiceAnswered { writer, by }
            }
            25 => Self::SummaryChoiceWithdrawn(open.unpack()?),
            _ => return Ok(None),
        }))
    }
}

/// Checks that a payload-less tag has an empty body.
pub(crate) fn unit<T>(open: &OpenEnum, value: T) -> Result<T, Error> {
    open.unpack::<()>()?;
    Ok(value)
}
