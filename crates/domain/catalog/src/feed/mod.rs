//! State-based catalog feeds, tombstones and floor semantics (S3-3 §2.3).
use crate::prelude::*;

use std::time::Duration;

use crate::{
    ArchivedFilter, FeedCursor, Project, SessionFilter, SessionIndexEntry, SessionLifecycle,
    TombstoneFloor,
};

/// Tombstones kept regardless of age.
pub const TOMBSTONE_KEEP_NEWEST: u64 = 4096;
/// Tombstones younger than this are kept regardless of rank.
pub const TOMBSTONE_KEEP_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// One coalesced change in the session-list feed. `ProjectRemoved` is reserved on the
/// wire and has no domain form: projects are never deleted (R-07).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CatalogChange {
    /// A project in its current state.
    ProjectUpsert(Box<Project>),
    /// A session in its current state.
    SessionUpsert(Box<SessionIndexEntry>),
    /// A session is gone or being deleted.
    SessionRemoved(SessionId),
}

/// A change and its feed position.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeedChange {
    /// Feed position.
    pub seq: ChangeSeq,
    /// The change.
    pub change: CatalogChange,
}

/// What a removal removed.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TombstoneTarget {
    /// A deleted session.
    Session(SessionId),
    /// A removed model profile.
    Profile(ProfileId),
}

/// A removal record.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Tombstone {
    /// Feed position.
    pub seq: ChangeSeq,
    /// What was removed.
    pub target: TombstoneTarget,
    /// When it was removed.
    pub removed_at: Timestamp,
    /// Who removed it.
    pub removed_by: Actor,
}

/// A feed's retained range. Read it before paging a snapshot: resuming from its
/// `head` afterwards replays anything that changed meanwhile, since upserts coalesce.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FeedPosition {
    floor: TombstoneFloor,
    head: FeedCursor,
}

/// How a reader continues from a cursor.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FeedResume {
    /// Changes after the cursor are complete.
    Changes,
    /// Removals may be lost, or the cursor comes from another history.
    SnapshotRequired,
}

/// One page of feed changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeedPage<T> {
    /// Entries in seq order.
    pub items: Vec<T>,
    /// Position after every row scanned, including rows hidden from `items`.
    pub next: FeedCursor,
    /// Whether rows remain after `next`.
    pub more: bool,
}

/// The result of reading a feed from a cursor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FeedRead<T> {
    /// The cursor is valid.
    Changes(FeedPage<T>),
    /// The reader must load a snapshot and resume from the [`FeedPosition`] head.
    SnapshotRequired,
}

/// The tombstone pruning policy at one instant.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TombstoneRetention {
    keep_after: Timestamp,
}

impl FeedPosition {
    /// Builds a position from the stored floor and the newest assigned seq.
    #[must_use]
    pub const fn new(floor: TombstoneFloor, head: FeedCursor) -> Self {
        Self { floor, head }
    }

    /// Returns the floor.
    #[must_use]
    pub const fn floor(self) -> TombstoneFloor {
        self.floor
    }

    /// Returns the newest assigned seq.
    #[must_use]
    pub const fn head(self) -> FeedCursor {
        self.head
    }

    /// Decides how `cursor` continues. A cursor equal to the floor is complete, since
    /// only seqs up to the floor were pruned. A cursor beyond the head cannot come
    /// from this history, so it also gets a snapshot.
    #[must_use]
    pub fn resume(self, cursor: FeedCursor) -> FeedResume {
        if cursor.get() < self.floor.get() || cursor > self.head {
            FeedResume::SnapshotRequired
        } else {
            FeedResume::Changes
        }
    }
}

impl SessionFilter {
    /// Projects a master-wide change into this view. A session archived out of the
    /// view reads as removed. Removals carry no project, and a client ignores an
    /// unknown id, so they always pass.
    #[must_use]
    pub fn apply(&self, change: FeedChange) -> Option<FeedChange> {
        let in_project = |project: ProjectId| self.project.is_none_or(|wanted| wanted == project);
        let seq = change.seq;
        match change.change {
            CatalogChange::ProjectUpsert(project) => {
                in_project(project.project_id).then_some(FeedChange {
                    seq,
                    change: CatalogChange::ProjectUpsert(project),
                })
            }
            CatalogChange::SessionUpsert(entry) => {
                let parts = entry.parts();
                if !in_project(parts.project_id) {
                    return None;
                }
                let hidden = self.archived == ArchivedFilter::Exclude
                    && matches!(parts.lifecycle, SessionLifecycle::Archived(_));
                let change = if hidden {
                    CatalogChange::SessionRemoved(parts.session_id)
                } else {
                    CatalogChange::SessionUpsert(entry)
                };
                Some(FeedChange { seq, change })
            }
            removed @ CatalogChange::SessionRemoved(_) => Some(FeedChange {
                seq,
                change: removed,
            }),
        }
    }
}

impl TombstoneRetention {
    /// Builds the policy in force at `now`.
    #[must_use]
    pub fn at(now: Timestamp) -> Self {
        Self {
            keep_after: now
                .checked_sub(TOMBSTONE_KEEP_AGE)
                .unwrap_or(Timestamp::UNIX_EPOCH),
        }
    }

    /// Returns the instant before which a tombstone counts as old.
    #[must_use]
    pub const fn keep_after(self) -> Timestamp {
        self.keep_after
    }

    /// A tombstone is pruned only when it is both outside the newest
    /// [`TOMBSTONE_KEEP_NEWEST`] and old. `newest_rank` is 0 for the newest.
    #[must_use]
    pub fn is_prunable(self, newest_rank: u64, removed_at: Timestamp) -> bool {
        newest_rank >= TOMBSTONE_KEEP_NEWEST && removed_at < self.keep_after
    }
}
