//! Lifecycle transitions and the archive and delete preconditions.
use crate::prelude::*;

use crate::{Precondition, QueuedCount, SessionStatus};

/// When and by whom something was archived.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Archival {
    /// When it was archived.
    pub at: Timestamp,
    /// Who archived it.
    pub by: Actor,
}

/// When and by whom a session delete was requested.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DeleteRequest {
    /// When the delete was requested.
    pub at: Timestamp,
    /// Who requested it.
    pub by: Actor,
}

/// A session's catalog lifecycle (S3-3 §8).
///
/// `Creating` and `Deleting` rows are hidden from clients, so transitions from
/// them report [`ErrorKind::NotFound`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SessionLifecycle {
    /// Between catalog tx1 and tx2 of create.
    Creating,
    /// Usable.
    Active,
    /// Read-only until unarchived.
    Archived(Archival),
    /// Being deleted; each remaining step is idempotent.
    Deleting(DeleteRequest),
}

/// What a session is doing, from the actor or derived from the index.
///
/// Passive record used only by the rule checks below.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct SessionActivity {
    /// Items waiting to run.
    pub queued_items: u16,
    /// Some item is running or stopping.
    pub running_or_stopping: bool,
    /// An approval is pending.
    pub pending_approval: bool,
}

impl SessionLifecycle {
    /// Applies an archive; repeating one keeps the first attribution.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotFound`] for a creating or deleting session.
    pub fn archive(self, archival: Archival) -> Result<Self, Error> {
        match self {
            Self::Active => Ok(Self::Archived(archival)),
            Self::Archived(_) => Ok(self),
            Self::Creating | Self::Deleting(_) => Err(hidden()),
        }
    }

    /// Applies an unarchive; an active session stays active.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotFound`] for a creating or deleting session.
    pub fn unarchive(self) -> Result<Self, Error> {
        match self {
            Self::Active | Self::Archived(_) => Ok(Self::Active),
            Self::Creating | Self::Deleting(_) => Err(hidden()),
        }
    }

    /// Applies catalog tx1 of delete; repeating it keeps the first request.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotFound`] for a creating session.
    pub fn delete(self, request: DeleteRequest) -> Result<Self, Error> {
        match self {
            Self::Active | Self::Archived(_) => Ok(Self::Deleting(request)),
            Self::Deleting(_) => Ok(self),
            Self::Creating => Err(hidden()),
        }
    }

    /// Checks that work commands are accepted.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::PreconditionFailed`] with
    /// [`Precondition::SessionArchived`] when archived, and
    /// [`ErrorKind::NotFound`] for a creating or deleting session.
    pub fn ensure_accepts_work(self) -> Result<(), Error> {
        match self {
            Self::Active => Ok(()),
            Self::Archived(_) => Err(catalog_err!(
                PreconditionFailed {
                    reason: Precondition::SessionArchived
                },
                "session is archived"
            )),
            Self::Creating | Self::Deleting(_) => Err(hidden()),
        }
    }
}

impl SessionActivity {
    /// Derives activity from the index mirror, as delete tx1 does (S3-3 §8.3).
    ///
    /// `AwaitingApproval` outranks `Running` in the status precedence, but both block.
    #[must_use]
    pub const fn from_index(status: SessionStatus, queued: QueuedCount) -> Self {
        Self {
            queued_items: queued.get(),
            running_or_stopping: matches!(status, SessionStatus::Running),
            pending_approval: matches!(status, SessionStatus::AwaitingApproval(..)),
        }
    }

    /// The archive rule (D10): no queued, running or stopping item, no pending approval.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::PreconditionFailed`] with [`Precondition::SessionBusy`].
    pub fn ensure_archivable(self) -> Result<(), Error> {
        if self.queued_items > 0 || self.running_or_stopping || self.pending_approval {
            return Err(self.busy("session has work in progress"));
        }
        Ok(())
    }

    /// The delete rule (R-11, O-3): no running or stopping item, no pending approval.
    /// Queued items are discarded and `error` status does not block.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::PreconditionFailed`] with [`Precondition::SessionBusy`].
    pub fn ensure_deletable(self) -> Result<(), Error> {
        if self.running_or_stopping || self.pending_approval {
            return Err(self.busy("session has a running item or a pending approval"));
        }
        Ok(())
    }

    #[track_caller]
    fn busy(self, message: &'static str) -> Error {
        catalog_err!(
            PreconditionFailed {
                reason: Precondition::SessionBusy(self)
            },
            message
        )
    }
}

fn hidden() -> Error {
    catalog_err!(
        NotFound {
            entity: CatalogEntity::Session
        },
        "session does not exist"
    )
}
