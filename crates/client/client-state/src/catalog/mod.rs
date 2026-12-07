//! Session list and project projection from the catalog feed.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use id_base::{MasterId, ProjectId, SessionId};
use protocol::{
    CatalogChange, Page, ProjectInfo, SessionListChanges, SessionListSnapshotPage, SessionSummary,
    Validate,
};

use crate::ports::{CatalogKey, CatalogRow, MAX_CATALOG_ROW_BYTES};
use crate::view::{Fetch, IntentFailure, ProjectView, SessionListView, SessionRow, ViewSource};
use crate::wire::inbound::{project_view, session_row};

/// Largest number of rows a buffered snapshot may hold.
const MAX_SNAPSHOT_ROWS: usize = 262_144;

#[derive(Debug, Default)]
struct SnapshotBuffer {
    projects: Vec<ProjectView>,
    sessions: Vec<SessionRow>,
    rows: Vec<CatalogRow>,
}

/// What the cache must learn from one feed frame.
#[derive(Debug, Default)]
pub(crate) struct CatalogDelta {
    pub(crate) rows: Vec<CatalogRow>,
    pub(crate) removed: Vec<CatalogKey>,
    pub(crate) cursor: Option<u64>,
}

/// One master's catalog: replaced at the snapshot's last page, then patched.
#[derive(Debug, Default)]
pub(crate) struct CatalogProjection {
    cursor: Option<u64>,
    projects: BTreeMap<ProjectId, ProjectView>,
    sessions: BTreeMap<SessionId, SessionRow>,
    pending: Option<SnapshotBuffer>,
    loaded: bool,
    fetch: Fetch,
    source: ViewSource,
    /// Rows the cache holds; kept across resets so a new snapshot removes stale ones.
    persisted: BTreeSet<CatalogKey>,
}

/// A postcard-encoded wire row as the cache stores it; `None` past the row bound.
fn bounded_row(
    key: CatalogKey,
    change_seq: u64,
    row: Result<Vec<u8>, postcard::Error>,
) -> Option<CatalogRow> {
    let row = row.ok()?;
    (row.len() <= MAX_CATALOG_ROW_BYTES).then_some(CatalogRow {
        key,
        change_seq,
        row,
    })
}

impl CatalogProjection {
    /// Forgets the rows and the cursor; the next subscription takes a snapshot.
    pub(crate) fn reset(&mut self) {
        let persisted = std::mem::take(&mut self.persisted);
        *self = Self {
            persisted,
            ..Self::default()
        };
    }

    /// Seeds the projection from cached rows, shown as [`ViewSource::Cache`]
    /// until the feed confirms them. Any unreadable row voids the whole seed.
    pub(crate) fn load_cached(
        &mut self,
        master: MasterId,
        cursor: Option<u64>,
        rows: &[CatalogRow],
    ) -> bool {
        self.persisted = rows.iter().map(|row| row.key).collect();
        let mut projects = BTreeMap::new();
        let mut sessions = BTreeMap::new();
        for row in rows {
            match row.key {
                CatalogKey::Project(_) => {
                    let Some(view) = postcard::from_bytes::<ProjectInfo>(&row.row)
                        .ok()
                        .filter(|info| info.validate().is_ok())
                        .and_then(|info| project_view(master, info).ok())
                    else {
                        return false;
                    };
                    projects.insert(*view.id.id(), view);
                }
                CatalogKey::Session(_) => {
                    let Some(view) = postcard::from_bytes::<SessionSummary>(&row.row)
                        .ok()
                        .filter(|summary| summary.validate().is_ok())
                        .and_then(|summary| session_row(master, summary).ok())
                    else {
                        return false;
                    };
                    sessions.insert(*view.id.id(), view);
                }
                CatalogKey::Profile(_) | CatalogKey::Attention(_) => {}
            }
        }
        let Some(cursor) = cursor else {
            return false;
        };
        self.projects = projects;
        self.sessions = sessions;
        self.cursor = Some(cursor);
        self.loaded = true;
        self.source = ViewSource::Cache;
        true
    }

    /// The feed answered: the rows are the master's again.
    pub(crate) fn confirmed(&mut self) {
        self.source = ViewSource::Master;
        self.loaded = true;
        self.fetch = Fetch::Idle;
    }
    /// The feed cursor to resume from; `None` asks for a snapshot.
    pub(crate) const fn cursor(&self) -> Option<u64> {
        self.cursor
    }

    /// A new subscription starts; a half-received snapshot is void.
    pub(crate) fn subscription_started(&mut self) {
        self.pending = None;
        self.fetch = Fetch::InFlight;
    }

    pub(crate) const fn fetch(&self) -> &Fetch {
        &self.fetch
    }

    pub(crate) fn fetch_failed(&mut self, failure: IntentFailure) {
        self.fetch = Fetch::Failed(failure);
        if self.loaded {
            self.source = ViewSource::Cache;
        }
        self.pending = None;
    }

    /// Buffers one page and swaps the projection in at the last page.
    /// Returns the cache delta at the last page, with rows encoded when `encode`.
    pub(crate) fn apply_snapshot(
        &mut self,
        master: MasterId,
        page: SessionListSnapshotPage,
        encode: bool,
    ) -> Result<Option<CatalogDelta>, Error> {
        let SessionListSnapshotPage {
            page: more,
            projects,
            sessions,
            cursor,
        } = page;
        let mut buffer = self.pending.take().unwrap_or_default();
        for project in projects {
            if encode {
                let key = CatalogKey::Project(project.project_id);
                let row = postcard::to_allocvec(&project);
                buffer.rows.extend(bounded_row(key, cursor.seq, row));
            }
            buffer.projects.push(project_view(master, project)?);
        }
        for session in sessions {
            if encode {
                let key = CatalogKey::Session(session.session_id);
                let row = postcard::to_allocvec(&session);
                buffer.rows.extend(bounded_row(key, cursor.seq, row));
            }
            buffer.sessions.push(session_row(master, session)?);
        }
        if buffer.projects.len().saturating_add(buffer.sessions.len()) > MAX_SNAPSHOT_ROWS {
            return Err(client_state_err!(
                Invalid { field: "snapshot" },
                "catalog snapshot is too large"
            ));
        }
        match more {
            Page::More => {
                self.pending = Some(buffer);
                Ok(None)
            }
            Page::Last => {
                let rows = std::mem::take(&mut buffer.rows);
                let current: BTreeSet<CatalogKey> = buffer
                    .projects
                    .iter()
                    .map(|project| CatalogKey::Project(*project.id.id()))
                    .chain(
                        buffer
                            .sessions
                            .iter()
                            .map(|session| CatalogKey::Session(*session.id.id())),
                    )
                    .collect();
                let removed = self
                    .persisted
                    .iter()
                    .filter(|key| !current.contains(key))
                    .copied()
                    .collect();
                self.persisted = rows.iter().map(|row| row.key).collect();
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
                self.source = ViewSource::Master;
                Ok(Some(CatalogDelta {
                    rows,
                    removed,
                    cursor: Some(cursor.seq),
                }))
            }
        }
    }

    /// Applies changes past the cursor. Stops at the first bad row, cursor unmoved.
    /// On error, `delta` holds what was applied before the bad row.
    pub(crate) fn apply_changes(
        &mut self,
        master: MasterId,
        changes: SessionListChanges,
        encode: bool,
        delta: &mut CatalogDelta,
    ) -> Result<(), Error> {
        for entry in changes.changes {
            if self.cursor.is_some_and(|cursor| entry.seq <= cursor) {
                continue;
            }
            match entry.change {
                CatalogChange::ProjectUpsert(project) => {
                    let key = CatalogKey::Project(project.project_id);
                    let row = encode
                        .then(|| bounded_row(key, entry.seq, postcard::to_allocvec(&project)))
                        .flatten();
                    let view = project_view(master, project)?;
                    self.projects.insert(*view.id.id(), view);
                    self.note_row(row, delta);
                }
                CatalogChange::ProjectRemoved(project) => {
                    self.projects.remove(&project);
                    self.note_removed(CatalogKey::Project(project), delta);
                }
                CatalogChange::SessionUpsert(session) => {
                    let key = CatalogKey::Session(session.session_id);
                    let row = encode
                        .then(|| bounded_row(key, entry.seq, postcard::to_allocvec(&session)))
                        .flatten();
                    let view = session_row(master, session)?;
                    self.sessions.insert(*view.id.id(), view);
                    self.note_row(row, delta);
                }
                CatalogChange::SessionRemoved(session) => {
                    self.sessions.remove(&session);
                    self.note_removed(CatalogKey::Session(session), delta);
                }
            }
            self.cursor = Some(entry.seq);
            delta.cursor = Some(entry.seq);
        }
        self.loaded = true;
        self.source = ViewSource::Master;
        Ok(())
    }

    fn note_row(&mut self, row: Option<CatalogRow>, delta: &mut CatalogDelta) {
        if let Some(row) = row {
            self.persisted.insert(row.key);
            delta.rows.push(row);
        }
    }

    fn note_removed(&mut self, key: CatalogKey, delta: &mut CatalogDelta) {
        if self.persisted.remove(&key) {
            delta.removed.push(key);
        }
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
            source: self.source,
        }
    }
}
