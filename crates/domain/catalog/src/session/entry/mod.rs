//! The session index row and the `summary_version`-guarded update rule.
use crate::prelude::*;

use id_base::{PlanId, SummaryChoiceId};

use crate::{
    AttentionChange, AttentionEntry, AttentionRecord, AttentionState, BootEpoch, CatalogChange,
    FeedChange, HeadSeq, QueuedCount, Resolutions, ResolvedApproval, SessionAvailability,
    SessionLifecycle, SessionMode, SessionStatus, SessionTitle, SummaryVersion, TitleSource,
};

/// The summary mirror; the session database holds the authoritative copy.
///
/// Passive record: each invariant is carried by its field's type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSummary {
    /// Session title.
    pub title: SessionTitle,
    /// Where the title came from.
    pub title_source: TitleSource,
    /// Derived status.
    pub status: SessionStatus,
    /// Tool mode.
    pub mode: SessionMode,
    /// Default model profile; a mirror without a foreign key.
    pub default_profile: Option<ProfileId>,
    /// Number of queued items.
    pub queued: QueuedCount,
    /// Time of the last durable event or queue change.
    pub last_activity_at: Timestamp,
    /// Session head seq this mirror reflects.
    pub indexed_through: HeadSeq,
    /// `session_state.summary_version` this mirror reflects.
    pub summary_version: SummaryVersion,
}

/// The fields of a [`SessionIndexEntry`], validated together on construction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionIndexParts {
    /// Session id.
    pub session_id: SessionId,
    /// Owning project.
    pub project_id: ProjectId,
    /// Catalog lifecycle.
    pub lifecycle: SessionLifecycle,
    /// On-disk availability.
    pub availability: SessionAvailability,
    /// Summary mirror.
    pub summary: SessionSummary,
    /// Last attention transition, when there was one.
    pub attention: Option<AttentionRecord>,
    /// Last approval resolution, when there was one.
    pub last_resolved: Option<ResolvedApproval>,
    /// Last plan that stopped waiting for a decision, when there was one.
    pub last_resolved_plan: Option<PlanId>,
    /// Last question which model writes a summary that ended, when there was one.
    pub last_resolved_choice: Option<SummaryChoiceId>,
    /// Boot epoch of an actor that has not closed cleanly.
    pub open_epoch: Option<BootEpoch>,
    /// Who created the session.
    pub created_by: Actor,
    /// When it was created.
    pub created_at: Timestamp,
    /// Feed position of the last change.
    pub change_seq: ChangeSeq,
}

/// A validated session index row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionIndexEntry {
    parts: SessionIndexParts,
}

/// A summary refresh reported by a session actor (S3-3 §8.6).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IndexUpdate {
    session_id: SessionId,
    summary: SessionSummary,
    attention: AttentionChange,
    resolved: Resolutions,
}

/// Why an index update changed nothing.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IndexUpdateDrop {
    /// Its `summary_version` is not newer than the row's.
    Stale,
    /// The row is creating or deleting and takes no summaries.
    Lifecycle,
}

/// The result of applying an index update.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IndexUpdateOutcome {
    /// The row changed and took this feed position.
    Applied(ChangeSeq),
    /// The row is unchanged and no feed position was consumed.
    Dropped(IndexUpdateDrop),
}

impl SessionSummary {
    /// The placeholder written by create tx1; tx2 replaces it with the real summary.
    #[must_use]
    pub const fn initial(
        title: SessionTitle,
        title_source: TitleSource,
        mode: SessionMode,
        default_profile: Option<ProfileId>,
        at: Timestamp,
    ) -> Self {
        Self {
            title,
            title_source,
            status: SessionStatus::Idle,
            mode,
            default_profile,
            queued: QueuedCount::ZERO,
            last_activity_at: at,
            indexed_through: HeadSeq::MIN,
            summary_version: SummaryVersion::MIN,
        }
    }
}

impl SessionIndexEntry {
    /// Validates a row.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Corrupt`] when the attention seq is newer than the row's
    /// `change_seq`, or a stored attention record contradicts the row's resolution.
    pub fn from_parts(parts: SessionIndexParts) -> Result<Self, Error> {
        if let Some(attention) = &parts.attention {
            if attention.seq > parts.change_seq {
                return Err(corrupt("attention seq is newer than the row"));
            }
            if attention.state == AttentionState::None
                && parts.last_resolved.is_none()
                && parts.last_resolved_plan.is_none()
                && parts.last_resolved_choice.is_none()
            {
                return Err(corrupt("cleared attention has no resolution"));
            }
        }
        Ok(Self { parts })
    }

    /// Returns the validated fields.
    #[must_use]
    pub const fn parts(&self) -> &SessionIndexParts {
        &self.parts
    }

    /// Returns the validated fields by value.
    #[must_use]
    pub fn into_parts(self) -> SessionIndexParts {
        self.parts
    }

    /// Applies an actor's update under the `summary_version` guard.
    ///
    /// A drop leaves the row untouched; older out-of-order updates end here.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Invalid`] when `update` belongs to another session.
    pub fn apply_update(
        &mut self,
        update: IndexUpdate,
        change_seq: ChangeSeq,
    ) -> Result<IndexUpdateOutcome, Error> {
        if update.session_id != self.parts.session_id {
            return Err(catalog_err!(
                Invalid {
                    field: "session_id"
                },
                "index update belongs to another session"
            ));
        }
        if matches!(
            self.parts.lifecycle,
            SessionLifecycle::Creating | SessionLifecycle::Deleting(_)
        ) {
            return Ok(IndexUpdateOutcome::Dropped(IndexUpdateDrop::Lifecycle));
        }
        if !update
            .summary
            .summary_version
            .supersedes(self.parts.summary.summary_version)
        {
            return Ok(IndexUpdateOutcome::Dropped(IndexUpdateDrop::Stale));
        }
        self.parts.summary = update.summary;
        self.parts.change_seq = change_seq;
        let Resolutions {
            approval,
            choice,
            plan,
        } = update.resolved;
        self.parts.last_resolved = approval.or(self.parts.last_resolved);
        self.parts.last_resolved_choice = choice.or(self.parts.last_resolved_choice);
        self.parts.last_resolved_plan = plan.or(self.parts.last_resolved_plan);
        if let AttentionChange::Set { state, at, detail } = update.attention {
            self.parts.attention = Some(AttentionRecord {
                state,
                at,
                seq: change_seq,
                detail,
            });
        }
        Ok(IndexUpdateOutcome::Applied(change_seq))
    }

    /// Returns the attention feed entry of this row, if it has one.
    #[must_use]
    pub fn attention_entry(&self) -> Option<AttentionEntry> {
        self.parts.attention.clone().map(|record| AttentionEntry {
            session_id: self.parts.session_id,
            project_id: self.parts.project_id,
            record,
            resolved: self.parts.last_resolved,
        })
    }

    /// Returns this row's session-list feed entry: creating rows are hidden and
    /// deleting rows read as removed (S3-3 §2.3).
    #[must_use]
    pub fn feed_change(&self) -> Option<FeedChange> {
        let change = match self.parts.lifecycle {
            SessionLifecycle::Creating => return None,
            SessionLifecycle::Deleting(_) => CatalogChange::SessionRemoved(self.parts.session_id),
            SessionLifecycle::Active | SessionLifecycle::Archived(_) => {
                CatalogChange::SessionUpsert(Box::new(self.clone()))
            }
        };
        Some(FeedChange {
            seq: self.parts.change_seq,
            change,
        })
    }

    /// Checks that work commands are accepted.
    ///
    /// # Errors
    ///
    /// Returns the lifecycle errors of [`SessionLifecycle::ensure_accepts_work`], or
    /// [`ErrorKind::SessionUnavailable`] when the session's files cannot be used.
    pub fn ensure_accepts_work(&self) -> Result<(), Error> {
        self.parts.lifecycle.ensure_accepts_work()?;
        match self.parts.availability {
            SessionAvailability::Ok => Ok(()),
            SessionAvailability::Unavailable(_) | SessionAvailability::Missing(_) => Err(
                catalog_err!(SessionUnavailable, "session files are not available"),
            ),
        }
    }
}

impl IndexUpdate {
    /// Builds an update.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Invalid`] on `attention` when attention for an
    /// approval or a choice disagrees with the status, or attention is cleared without
    /// the resolution that announces it (R-08).
    pub fn new(
        session_id: SessionId,
        summary: SessionSummary,
        attention: AttentionChange,
        resolved: Resolutions,
    ) -> Result<Self, Error> {
        if let AttentionChange::Set { state, .. } = &attention {
            let consistent = match state {
                AttentionState::AwaitingApproval { approval_id, .. } => {
                    summary.status.oldest_approval() == Some(*approval_id)
                }
                AttentionState::AwaitingChoice { choice_id } => {
                    summary.status.open_choice() == Some(*choice_id)
                }
                AttentionState::None => !resolved.is_empty(),
                AttentionState::PlanReady { .. }
                | AttentionState::TurnFinished { .. }
                | AttentionState::TurnFailed { .. }
                | AttentionState::Interrupted { .. } => true,
            };
            if !consistent {
                return Err(catalog_err!(
                    Invalid { field: "attention" },
                    "attention transition contradicts the summary"
                ));
            }
        }
        Ok(Self {
            session_id,
            summary,
            attention,
            resolved,
        })
    }

    /// Returns the target session.
    #[must_use]
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the new summary.
    #[must_use]
    pub const fn summary(&self) -> &SessionSummary {
        &self.summary
    }

    /// Returns the attention transition.
    #[must_use]
    pub const fn attention(&self) -> &AttentionChange {
        &self.attention
    }

    /// Returns what no longer waits for a person.
    #[must_use]
    pub const fn resolved(&self) -> Resolutions {
        self.resolved
    }
}

fn corrupt(detail: &'static str) -> Error {
    catalog_err!(
        Corrupt {
            entity: CatalogEntity::Session,
            detail
        },
        detail
    )
}
