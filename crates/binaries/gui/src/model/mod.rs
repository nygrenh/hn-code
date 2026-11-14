//! What the shell shows: client-state snapshots for the session list and opened transcripts.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashMap;
use std::sync::Arc;

use client_state::re_exports::{ProjectId, SessionId};
use client_state::view::{ProjectView, Q, SessionListView, SessionRow, SessionView};

/// Snapshots from one master; the runtime replaces them as events arrive.
#[derive(Clone, Debug, Default)]
pub(crate) struct Model {
    /// Projects and sessions.
    pub(crate) list: SessionListView,
    /// Opened transcripts.
    pub(crate) transcripts: HashMap<Q<SessionId>, Arc<SessionView>>,
}

impl Model {
    /// The list row of `id`.
    pub(crate) fn row(&self, id: Q<SessionId>) -> Option<&SessionRow> {
        self.list.sessions.iter().find(|s| s.id == id)
    }

    /// The project of a row.
    pub(crate) fn project_of(&self, row: &SessionRow) -> Option<&ProjectView> {
        self.list
            .projects
            .iter()
            .find(|p| p.id.master() == row.id.master() && *p.id.id() == row.project)
    }

    /// The sessions of `project`, newest activity first.
    pub(crate) fn sessions_in(&self, project: Q<ProjectId>) -> impl Iterator<Item = &SessionRow> {
        self.list
            .sessions_in(*project.id())
            .filter(move |s| s.id.master() == project.master())
    }

    /// The opened transcript of `id`.
    pub(crate) fn transcript(&self, id: Q<SessionId>) -> Option<&SessionView> {
        self.transcripts.get(&id).map(Arc::as_ref)
    }

    /// The session with the newest activity.
    pub(crate) fn newest(&self) -> Option<Q<SessionId>> {
        self.list.sessions.first().map(|s| s.id)
    }
}
