//! Registered projects (S3-1 §2.12).
use crate::prelude::*;

use crate::{
    Archival, EnvironmentSummary, Precondition, Revision, UnarchiveProject, UpdateProject,
    macros::reject_nul,
};

text_newtype!(
    /// A project's display name.
    ProjectName,
    "project_name",
    1,
    128
);
text_newtype!(
    /// A canonical absolute repository path; `realpath` runs in the workspace layer.
    RepoPath,
    "repo_path",
    2,
    4096,
    check_repo_path
);

/// A registered project.
///
/// Passive record: each invariant is carried by its field's type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Project {
    /// Project id.
    pub project_id: ProjectId,
    /// Display name.
    pub name: ProjectName,
    /// Canonical repository path, unique per master.
    pub repo_path: RepoPath,
    /// Who registered it.
    pub created_by: Actor,
    /// When it was registered.
    pub created_at: Timestamp,
    /// When it last changed.
    pub updated_at: Timestamp,
    /// Optimistic-concurrency revision.
    pub revision: Revision,
    /// Set once archived; projects are never deleted.
    pub archived: Option<Archival>,
    /// Its captured environment; `None` means commands use the baseline.
    pub environment: Option<EnvironmentSummary>,
    /// Feed position of the last change.
    pub change_seq: ChangeSeq,
}

impl Project {
    /// Checks that new sessions may be created in this project.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::PreconditionFailed`] with
    /// [`Precondition::ProjectArchived`] for an archived project.
    pub fn ensure_open(&self) -> Result<(), Error> {
        if self.archived.is_some() {
            return Err(catalog_err!(
                PreconditionFailed {
                    reason: Precondition::ProjectArchived
                },
                "project is archived"
            ));
        }
        Ok(())
    }

    /// Checks the archive rule: every session of the project must be archived.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::PreconditionFailed`] with
    /// [`Precondition::ActiveSessions`] when `non_archived_sessions` is not zero.
    pub fn ensure_archivable(&self, non_archived_sessions: u32) -> Result<(), Error> {
        if non_archived_sessions > 0 {
            return Err(catalog_err!(
                PreconditionFailed {
                    reason: Precondition::ActiveSessions {
                        count: non_archived_sessions
                    }
                },
                "project still has sessions that are not archived"
            ));
        }
        Ok(())
    }

    /// Applies `command` and bumps the revision; the store assigns `change_seq`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Invalid`] on `update` when the command changes nothing,
    /// [`ErrorKind::PreconditionFailed`] with [`Precondition::ProjectArchived`] for an
    /// archived project, [`ErrorKind::Conflict`] on `revision` when the expected revision
    /// is stale, and the revision overflow error. On error `self` is unchanged.
    pub fn apply_update(&mut self, command: UpdateProject) -> Result<(), Error> {
        if command.name.is_none() {
            return Err(catalog_err!(
                Invalid { field: "update" },
                "project update changes nothing"
            ));
        }
        self.ensure_open()?;
        self.ensure_revision(command.expected_revision)?;
        let revision = self.revision.next()?;
        if let Some(name) = command.name {
            self.name = name;
        }
        self.updated_at = command.at;
        self.revision = revision;
        Ok(())
    }

    /// Clears the archival and bumps the revision; the store assigns `change_seq`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::PreconditionFailed`] with [`Precondition::ProjectOpen`] for a
    /// project that is not archived, [`ErrorKind::Conflict`] on `revision` when the
    /// expected revision is stale, and the revision overflow error. On error `self` is
    /// unchanged.
    pub fn apply_unarchive(&mut self, command: UnarchiveProject) -> Result<(), Error> {
        if self.archived.is_none() {
            return Err(catalog_err!(
                PreconditionFailed {
                    reason: Precondition::ProjectOpen {
                        current: self.revision
                    }
                },
                "project is not archived"
            ));
        }
        self.ensure_revision(command.expected_revision)?;
        self.revision = self.revision.next()?;
        self.archived = None;
        self.updated_at = command.at;
        Ok(())
    }

    /// Checks an update's expected revision.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Conflict`] on `revision` when `expected` is stale.
    pub fn ensure_revision(&self, expected: Revision) -> Result<(), Error> {
        if self.revision != expected {
            return Err(catalog_err!(
                Conflict {
                    entity: CatalogEntity::Project,
                    field: "revision"
                },
                "project revision is stale"
            ));
        }
        Ok(())
    }
}

fn check_repo_path(value: &str) -> Result<(), Error> {
    reject_nul(value, "repo_path")?;
    if value.starts_with('/') {
        Ok(())
    } else {
        Err(catalog_err!(
            Invalid { field: "repo_path" },
            "repository path is not absolute"
        ))
    }
}
