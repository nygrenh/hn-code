//! Typed `precondition_failed.current` (`OpenEnum` tags 1-17).
use crate::prelude::*;

use id_base::ProjectId;

use crate::types::{
    ApprovalState, EnvironmentProblemW, ItemStateW, OpenEnum, SessionStatus, WireActor,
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
            | Self::Environment(_) => Ok(()),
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
            _ => return Ok(None),
        }))
    }
}

/// Checks that a payload-less tag has an empty body.
pub(crate) fn unit<T>(open: &OpenEnum, value: T) -> Result<T, Error> {
    open.unpack::<()>()?;
    Ok(value)
}
