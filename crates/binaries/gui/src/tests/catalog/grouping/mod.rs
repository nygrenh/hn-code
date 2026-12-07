//! Sidebar grouping by master and project, local filtering and server hits.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::projects::{Filter, groups};

use super::{renamed, two_masters};

const ALL: Filter<'static> = Filter {
    query: "",
    archived: false,
};

#[test]
fn one_master_groups_project_then_session_without_master_headings() {
    let model = crate::demo::model().unwrap();
    let grouped = groups(&model, ALL, []);
    assert_eq!(grouped.len(), 1);
    assert!(grouped[0].master.is_none());
    let names: Vec<_> = grouped[0]
        .projects
        .iter()
        .map(|g| g.project.name.as_str())
        .collect();
    assert_eq!(names, vec!["hn-code", "dotfiles"]);
    assert_eq!(grouped[0].projects[0].sessions.len(), 3);
}

#[test]
fn two_masters_group_master_then_project_then_session() {
    let (model, other) = two_masters();
    let grouped = groups(&model, ALL, []);
    let masters: Vec<_> = grouped
        .iter()
        .map(|g| g.master.map(|m| m.label.as_str()))
        .collect();
    assert_eq!(masters, vec![Some("demo"), Some("server")]);
    let server = &grouped[1];
    assert_eq!(server.master.map(|m| m.id), Some(other));
    assert_eq!(server.projects.len(), 1);
    assert_eq!(server.projects[0].sessions[0].title, "Deploy the master");
    assert!(
        grouped[0]
            .projects
            .iter()
            .all(|g| g.project.id.master() != other),
        "a master's group holds only its own projects"
    );
}

#[test]
fn archived_sessions_and_projects_are_hidden_until_shown() {
    let mut model = crate::demo::model().unwrap();
    model.list.sessions[1].archived = true;
    model.list.projects[1].archived = true;
    let hidden = groups(&model, ALL, []);
    assert_eq!(hidden[0].projects.len(), 1);
    assert_eq!(hidden[0].projects[0].sessions.len(), 2);
    let shown = Filter {
        archived: true,
        ..ALL
    };
    let shown = groups(&model, shown, []);
    assert_eq!(shown[0].projects.len(), 2);
    assert_eq!(shown[0].projects[0].sessions.len(), 3);
}

#[test]
fn search_lists_local_title_matches_and_server_hits_and_drops_empty_projects() {
    let model = crate::demo::model().unwrap();
    let query = Filter {
        query: " OUTBOX ",
        archived: false,
    };
    let local = groups(&model, query, []);
    assert_eq!(local[0].projects.len(), 1);
    assert_eq!(local[0].projects[0].sessions[0].title, "Bound the outbox");
    // The master matched a row by other means, and one the feed lacks.
    let hit = model.list.sessions[2].clone();
    let unlisted = renamed(&model.list.sessions[0], 0x77, "Old outbox work");
    let found = [hit.clone(), unlisted.clone(), hit.clone()];
    let grouped = groups(&model, query, found.iter());
    let ids: Vec<_> = grouped[0]
        .projects
        .iter()
        .flat_map(|g| g.sessions.iter().map(|s| s.id))
        .collect();
    assert_eq!(ids.len(), 3, "duplicates are listed once: {ids:?}");
    assert!(ids.contains(&hit.id) && ids.contains(&unlisted.id));
}

#[test]
fn search_without_hits_on_a_master_drops_its_group() {
    let (model, _) = two_masters();
    let query = Filter {
        query: "deploy",
        archived: false,
    };
    let grouped = groups(&model, query, []);
    assert_eq!(grouped.len(), 1);
    assert_eq!(grouped[0].master.map(|m| m.label.as_str()), Some("server"));
}
