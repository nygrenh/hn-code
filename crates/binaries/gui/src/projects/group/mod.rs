//! Sidebar grouping: master → project → session, or project → session when
//! only one master is registered.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::HashSet;

use client_state::re_exports::SessionId;
use client_state::view::{ProjectView, Q, SessionRow};

use crate::model::{MasterRow, Model};

/// Which rows the sidebar lists.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Filter<'a> {
    /// Search text; empty lists every row.
    pub(crate) query: &'a str,
    /// Whether archived projects and sessions are listed.
    pub(crate) archived: bool,
}

impl Filter<'_> {
    fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// Whether `row` matches locally: its title contains the query, ignoring case.
    fn matches(&self, row: &SessionRow) -> bool {
        let query = self.query.trim().to_lowercase();
        query.is_empty() || row.title.to_lowercase().contains(&query)
    }
}

/// One project and its listed sessions, newest activity first.
#[derive(Debug)]
pub(crate) struct ProjectGroup<'a> {
    /// The project.
    pub(crate) project: &'a ProjectView,
    /// Its sessions.
    pub(crate) sessions: Vec<&'a SessionRow>,
}

/// One master's projects; `master` is `None` when only one master is registered.
#[derive(Debug)]
pub(crate) struct MasterGroup<'a> {
    /// The master heading.
    pub(crate) master: Option<&'a MasterRow>,
    /// Its projects, by name.
    pub(crate) projects: Vec<ProjectGroup<'a>>,
}

/// Groups the model's sessions under projects, and projects under masters
/// when more than one is registered.
///
/// While searching, a session is listed when its title matches locally or a
/// master returned it (`found`), and projects without hits are dropped.
pub(crate) fn groups<'a>(
    model: &'a Model,
    filter: Filter<'_>,
    found: impl IntoIterator<Item = &'a SessionRow>,
) -> Vec<MasterGroup<'a>> {
    let searching = filter.searching();
    let mut extra: Vec<&'a SessionRow> = Vec::new();
    let mut hit: HashSet<Q<SessionId>> = HashSet::new();
    for row in found {
        // Rows the feed lacks are listed from the answer itself.
        if hit.insert(row.id) && model.row(row.id).is_none() {
            extra.push(row);
        }
    }
    let listed = |row: &SessionRow| {
        (filter.archived || !row.archived) && (filter.matches(row) || hit.contains(&row.id))
    };
    let project_group = |project: &'a ProjectView| {
        let mut sessions: Vec<&'a SessionRow> = model
            .sessions_in(project.id)
            .chain(extra.iter().copied().filter(|row| {
                row.id.master() == project.id.master() && row.project == *project.id.id()
            }))
            .filter(|row| listed(row))
            .collect();
        sessions.sort_by_key(|row| std::cmp::Reverse(row.last_activity));
        ProjectGroup { project, sessions }
    };
    let keep = |group: &ProjectGroup<'_>| {
        (filter.archived || !group.project.archived) && (!searching || !group.sessions.is_empty())
    };
    let projects_of = |master: Option<&MasterRow>| -> Vec<ProjectGroup<'a>> {
        model
            .list
            .projects
            .iter()
            .filter(|project| master.is_none_or(|m| project.id.master() == m.id))
            .map(project_group)
            .filter(keep)
            .collect()
    };
    if model.masters.len() <= 1 {
        return vec![MasterGroup {
            master: None,
            projects: projects_of(None),
        }];
    }
    model
        .masters
        .iter()
        .map(|master| MasterGroup {
            master: Some(master),
            projects: projects_of(Some(master)),
        })
        .filter(|group| !searching || !group.projects.is_empty())
        .collect()
}
