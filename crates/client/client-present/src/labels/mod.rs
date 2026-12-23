//! Naming fallbacks and per-snapshot disambiguation.
use crate::prelude::*;

use std::collections::HashMap;

use client_state::re_exports::SessionId;
use client_state::view::{ProjectView, Q, SessionRow};

use crate::absolute;

/// Whether the surrounding UI already identifies the project.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionLabelScope {
    /// Include project names when they disambiguate duplicate session titles.
    AcrossProjects,
    /// Use the start time to distinguish duplicate titles.
    WithinProject,
}

fn name_or<'a>(name: &'a str, fallback: &'static str) -> &'a str {
    let name = name.trim();
    if name.is_empty() { fallback } else { name }
}

/// The display name of a session.
pub fn session_name(name: &str) -> &str {
    name_or(name, "Untitled session")
}

/// The display name of a project.
pub fn project_name(name: &str) -> &str {
    name_or(name, "Unnamed project")
}

/// The display name of a profile.
pub fn profile_name(name: &str) -> &str {
    name_or(name, "Unnamed profile")
}

/// The display name of a master.
pub fn master_name(name: &str) -> &str {
    name_or(name, "Unnamed master")
}

/// The display name of a paired device.
pub fn device_name(name: &str) -> &str {
    name_or(name, "Unnamed device")
}

/// Builds session labels once for a snapshot using master-qualified IDs.
pub fn session_labels(
    sessions: &[SessionRow],
    projects: &[ProjectView],
    scope: SessionLabelScope,
    offset: UtcOffset,
) -> HashMap<Q<SessionId>, String> {
    let project_names: HashMap<_, _> = projects
        .iter()
        .map(|project| (project.id, project_name(&project.name)))
        .collect();
    let mut titles = HashMap::new();
    let mut by_project = HashMap::new();
    let entries: Vec<_> = sessions
        .iter()
        .map(|session| {
            let title = session_name(&session.title);
            let project = match scope {
                SessionLabelScope::AcrossProjects => project_names
                    .get(&Q::new(session.id.master(), session.project))
                    .copied(),
                SessionLabelScope::WithinProject => None,
            };
            *titles.entry(title).or_insert(0_u32) += 1;
            *by_project.entry((title, project)).or_insert(0_u32) += 1;
            (session, title, project)
        })
        .collect();
    entries
        .into_iter()
        .map(|(session, title, project)| {
            let label = if titles.get(title) == Some(&1) {
                title.to_owned()
            } else if let Some(name) = project {
                if by_project.get(&(title, project)) == Some(&1) {
                    format!("{title} in {name}")
                } else {
                    format!(
                        "{title} in {name} (started {})",
                        absolute(session.created_at, offset)
                    )
                }
            } else {
                format!("{title} (started {})", absolute(session.created_at, offset))
            };
            (session.id, label)
        })
        .collect()
}
