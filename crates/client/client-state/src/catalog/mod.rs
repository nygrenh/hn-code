//! Session list and project projection from the catalog feed.
use crate::prelude::*;

use std::collections::BTreeMap;

use id_base::{MasterId, ProjectId, SessionId};
use protocol::{CatalogChange, Page, SessionListChanges, SessionListSnapshotPage};

use crate::view::{ProjectView, SessionListView, SessionRow};
use crate::wire::inbound::{project_view, session_row};

/// Largest number of rows a buffered snapshot may hold.
const MAX_SNAPSHOT_ROWS: usize = 262_144;

#[derive(Debug, Default)]
struct SnapshotBuffer {
    projects: Vec<ProjectView>,
    sessions: Vec<SessionRow>,
}

/// One master's catalog: replaced at the snapshot's last page, then patched.
#[derive(Debug, Default)]
pub(crate) struct CatalogProjection {
    cursor: Option<u64>,
    projects: BTreeMap<ProjectId, ProjectView>,
    sessions: BTreeMap<SessionId, SessionRow>,
    pending: Option<SnapshotBuffer>,
    loaded: bool,
}

impl CatalogProjection {
    /// The feed cursor to resume from; `None` asks for a snapshot.
    pub(crate) const fn cursor(&self) -> Option<u64> {
        self.cursor
    }

    /// A new subscription starts; a half-received snapshot is void.
    pub(crate) fn subscription_started(&mut self) {
        self.pending = None;
    }

    /// Buffers one page and swaps the projection in at the last page.
    pub(crate) fn apply_snapshot(
        &mut self,
        master: MasterId,
        page: SessionListSnapshotPage,
    ) -> Result<(), Error> {
        let SessionListSnapshotPage {
            page: more,
            projects,
            sessions,
            cursor,
        } = page;
        let mut buffer = self.pending.take().unwrap_or_default();
        for project in projects {
            buffer.projects.push(project_view(master, project)?);
        }
        for session in sessions {
            buffer.sessions.push(session_row(master, session)?);
        }
        if buffer.projects.len().saturating_add(buffer.sessions.len()) > MAX_SNAPSHOT_ROWS {
            return Err(client_state_err!(
                Invalid { field: "snapshot" },
                "catalog snapshot is too large"
            ));
        }
        match more {
            Page::More => self.pending = Some(buffer),
            Page::Last => {
                self.projects = buffer
                    .projects
                    .into_iter()
                    .map(|project| (*project.id.id(), project))
                    .collect();
                self.sessions = buffer
                    .sessions
                    .into_iter()
                    .map(|session| (*session.id.id(), session))
                    .collect();
                self.cursor = Some(cursor.seq);
                self.loaded = true;
            }
        }
        Ok(())
    }

    /// Applies changes past the cursor. Stops at the first bad row, cursor unmoved.
    pub(crate) fn apply_changes(
        &mut self,
        master: MasterId,
        changes: SessionListChanges,
    ) -> Result<(), Error> {
        for entry in changes.changes {
            if self.cursor.is_some_and(|cursor| entry.seq <= cursor) {
                continue;
            }
            match entry.change {
                CatalogChange::ProjectUpsert(project) => {
                    let view = project_view(master, project)?;
                    self.projects.insert(*view.id.id(), view);
                }
                CatalogChange::ProjectRemoved(project) => {
                    self.projects.remove(&project);
                }
                CatalogChange::SessionUpsert(session) => {
                    let view = session_row(master, session)?;
                    self.sessions.insert(*view.id.id(), view);
                }
                CatalogChange::SessionRemoved(session) => {
                    self.sessions.remove(&session);
                }
            }
            self.cursor = Some(entry.seq);
        }
        self.loaded = true;
        Ok(())
    }

    /// A reply may trail the feed: a revision never moves backwards.
    pub(crate) fn note_project(&mut self, project: &ProjectView) {
        let id = *project.id.id();
        if self
            .projects
            .get(&id)
            .is_none_or(|known| known.revision <= project.revision)
        {
            self.projects.insert(id, project.clone());
        }
    }

    /// Rows have no revision, so a reply only adds rows the feed has not delivered.
    pub(crate) fn note_session(&mut self, session: &SessionRow) {
        self.sessions
            .entry(*session.id.id())
            .or_insert_with(|| session.clone());
    }

    /// This client's own rename, archive or unarchive committed: the reply row
    /// is at least as new as anything the feed delivered before it.
    pub(crate) fn replace_session(&mut self, session: SessionRow) {
        self.sessions.insert(*session.id.id(), session);
    }

    /// This client's delete committed; the feed's removal may follow.
    pub(crate) fn remove_session(&mut self, session: SessionId) {
        self.sessions.remove(&session);
    }

    pub(crate) fn view(&self) -> SessionListView {
        let mut projects: Vec<ProjectView> = self.projects.values().cloned().collect();
        projects.sort_by(|left, right| left.name.cmp(&right.name));
        let mut sessions: Vec<SessionRow> = self.sessions.values().cloned().collect();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.last_activity));
        SessionListView {
            projects,
            sessions,
            loaded: self.loaded,
        }
    }
}
