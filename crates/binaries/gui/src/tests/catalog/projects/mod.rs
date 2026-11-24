//! Project rename and archive from the project dialog produce their intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, Mutation, Replayed,
};

use crate::app::{App, Message};
use crate::projects::{CatalogMsg, DialogMsg, archive_blocked};

use super::{cat, demo, reply};

fn dialog(app: &mut App, m: DialogMsg) {
    cat(app, CatalogMsg::Dialog(m));
}

fn fail(app: &mut App, id: IntentId) {
    let status = IntentStatus::Failed(IntentFailure::NotConnected);
    drop(app.update(Message::Client(ClientEvent::Intent { id, status })));
}

#[test]
fn rename_project_sends_the_trimmed_name_against_the_shown_revision() {
    let (mut app, recorder) = demo();
    let project = app.model.list.projects[0].clone();
    dialog(&mut app, DialogMsg::Open);
    dialog(&mut app, DialogMsg::RenameStart(project.id));
    assert_eq!(
        app.catalog.dialog.as_ref().and_then(|d| d.rename.clone()),
        Some((project.id, project.name.clone())),
        "rename starts from the current name"
    );
    dialog(&mut app, DialogMsg::RenameInput("  renamed ".into()));
    dialog(&mut app, DialogMsg::RenameSubmit);
    let sent = recorder.take();
    assert_eq!(
        sent.iter().map(|(_, i)| i).collect::<Vec<_>>(),
        vec![&Intent::Mutate(Mutation::UpdateProject {
            project: project.id,
            expected_revision: project.revision,
            name: Some("renamed".into()),
            default_branch: None,
        })]
    );
    assert!(
        app.catalog
            .dialog
            .as_ref()
            .is_some_and(|d| d.rename.is_none())
    );
    let mut updated = project;
    updated.name = "renamed".into();
    reply(
        &mut app,
        sent[0].0,
        IntentReply::Project(updated, Replayed::No),
    );
    assert!(app.notice.is_none());
    assert!(!app.catalog.tracked.contains_key(&sent[0].0));
}

#[test]
fn empty_or_unchanged_project_name_sends_nothing() {
    let (mut app, recorder) = demo();
    let project = app.model.list.projects[0].clone();
    dialog(&mut app, DialogMsg::Open);
    for name in ["   ".to_owned(), format!(" {} ", project.name)] {
        dialog(&mut app, DialogMsg::RenameStart(project.id));
        dialog(&mut app, DialogMsg::RenameInput(name));
        dialog(&mut app, DialogMsg::RenameSubmit);
    }
    assert!(recorder.intents().is_empty());
    assert!(
        app.catalog
            .dialog
            .as_ref()
            .is_some_and(|d| d.rename.is_none())
    );
}

#[test]
fn rename_cancel_sends_nothing() {
    let (mut app, recorder) = demo();
    let project = app.model.list.projects[0].id;
    dialog(&mut app, DialogMsg::Open);
    dialog(&mut app, DialogMsg::RenameStart(project));
    dialog(&mut app, DialogMsg::RenameInput("other".into()));
    dialog(&mut app, DialogMsg::RenameCancel);
    dialog(&mut app, DialogMsg::RenameSubmit);
    assert!(recorder.intents().is_empty());
}

#[test]
fn rename_needs_the_dialog_open() {
    let (mut app, recorder) = demo();
    let project = app.model.list.projects[0].id;
    dialog(&mut app, DialogMsg::RenameStart(project));
    dialog(&mut app, DialogMsg::RenameSubmit);
    assert!(recorder.intents().is_empty());
    assert!(app.catalog.dialog.is_none());
}

/// Marks every listed session archived, so no project has live sessions.
fn archive_all_sessions(app: &mut App) {
    let mut model = (*app.model).clone();
    for row in &mut model.list.sessions {
        row.archived = true;
    }
    drop(app.update(Message::Snapshot(std::sync::Arc::new(model))));
}

#[test]
fn archive_project_sends_archive_project() {
    let (mut app, recorder) = demo();
    archive_all_sessions(&mut app);
    let project = app.model.list.projects[1].id;
    dialog(&mut app, DialogMsg::Open);
    dialog(&mut app, DialogMsg::Archive(project));
    assert_eq!(
        recorder.intents(),
        vec![Intent::Mutate(Mutation::ArchiveProject { project })]
    );
}

#[test]
fn failed_project_rename_and_archive_become_the_notice() {
    let (mut app, recorder) = demo();
    let project = app.model.list.projects[0].id;
    dialog(&mut app, DialogMsg::Open);
    dialog(&mut app, DialogMsg::RenameStart(project));
    dialog(&mut app, DialogMsg::RenameInput("renamed".into()));
    dialog(&mut app, DialogMsg::RenameSubmit);
    let (id, _) = recorder.take().remove(0);
    fail(&mut app, id);
    let notice = app.notice.take().unwrap_or_default();
    assert!(notice.starts_with("Project not renamed"), "{notice}");

    archive_all_sessions(&mut app);
    dialog(&mut app, DialogMsg::Archive(project));
    let (id, _) = recorder.take().remove(0);
    fail(&mut app, id);
    let notice = app.notice.take().unwrap_or_default();
    assert!(notice.starts_with("Project not archived"), "{notice}");
}

#[test]
fn a_project_with_live_sessions_is_not_archived() {
    let (mut app, recorder) = demo();
    let project = app.model.list.projects[0].id;
    let live = app.live_sessions(project);
    assert!(live > 0, "the demo project has sessions");
    dialog(&mut app, DialogMsg::Open);
    drop(app.view());
    dialog(&mut app, DialogMsg::Archive(project));
    assert!(recorder.intents().is_empty());
    let note = app.catalog.dialog.as_ref().unwrap().note.clone().unwrap();
    assert_eq!(note, archive_blocked(live));

    // Archived sessions do not block it.
    archive_all_sessions(&mut app);
    assert_eq!(app.live_sessions(project), 0);
    dialog(&mut app, DialogMsg::Archive(project));
    assert_eq!(
        recorder.intents(),
        vec![Intent::Mutate(Mutation::ArchiveProject { project })]
    );
}
