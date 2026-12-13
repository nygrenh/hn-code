//! Session management, search and project registration produce their intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{
    IncludeArchived, Intent, IntentFailure, IntentReply, IntentStatus, Mutation, ReadRequest,
    Replayed,
};

use crate::app::Message;
use crate::projects::{CatalogMsg, DialogMsg};

use super::{action_status, app_with, cat, demo, read_reply, renamed, reply, two_masters};

#[test]
fn new_session_button_opens_a_draft_without_mutation() {
    let (mut app, recorder) = demo();
    let project = app.model.list.projects[1].id;
    cat(&mut app, CatalogMsg::NewSession(project));
    assert!(recorder.take().is_empty());
    let wizard = app.layers.wizard().unwrap();
    assert_eq!(wizard.inputs().project, Some(project));
    assert_eq!(wizard.flow.current(), 1, "starts at the model step");
    drop(app.view());
}

#[test]
fn rename_sends_the_trimmed_title_and_an_empty_one_sends_nothing() {
    let (mut app, recorder) = demo();
    let session = app.model.list.sessions[1].id;
    cat(&mut app, CatalogMsg::StartRename(session));
    assert_eq!(
        app.layers.session_rename().map(|(_, t)| t.as_str()),
        Some("Explain the session actor"),
        "rename starts from the current title"
    );
    cat(&mut app, CatalogMsg::RenameInput("  Actor notes ".into()));
    cat(&mut app, CatalogMsg::RenameSubmit);
    assert_eq!(
        recorder.intents(),
        vec![Intent::Mutate(Mutation::RenameSession {
            session,
            title: "Actor notes".into(),
        })]
    );
    cat(&mut app, CatalogMsg::StartRename(session));
    cat(&mut app, CatalogMsg::RenameInput("   ".into()));
    cat(&mut app, CatalogMsg::RenameSubmit);
    assert!(recorder.intents().is_empty());
    assert!(app.layers.session_rename().is_none());
}

#[test]
fn archive_and_unarchive_send_their_mutations_and_close_the_menu() {
    let (mut app, recorder) = demo();
    let session = app.model.list.sessions[0].id;
    cat(&mut app, CatalogMsg::Menu(session));
    assert_eq!(app.layers.session_menu().copied(), Some(session));
    cat(&mut app, CatalogMsg::Archive(session));
    assert!(app.layers.session_menu().copied().is_none());
    cat(&mut app, CatalogMsg::Unarchive(session));
    assert_eq!(
        recorder.intents(),
        vec![
            Intent::Mutate(Mutation::ArchiveSession { session }),
            Intent::Mutate(Mutation::UnarchiveSession { session }),
        ]
    );
}

#[test]
fn delete_sends_nothing_until_confirmed() {
    let (mut app, recorder) = demo();
    let session = app.model.list.sessions[2].id;
    cat(&mut app, CatalogMsg::Delete(session));
    assert!(recorder.intents().is_empty(), "asking is not deleting");
    assert!(
        matches!(app.layers.top(), Some(crate::app::Layer::DeleteSession(target)) if **target == session)
    );
    cat(&mut app, CatalogMsg::CancelDelete);
    cat(&mut app, CatalogMsg::ConfirmDelete);
    assert!(
        recorder.intents().is_empty(),
        "a cancelled delete stays cancelled"
    );
    cat(&mut app, CatalogMsg::Delete(session));
    cat(&mut app, CatalogMsg::ConfirmDelete);
    cat(&mut app, CatalogMsg::ConfirmDelete);
    assert_eq!(
        recorder.intents(),
        vec![Intent::Mutate(Mutation::DeleteSession { session })],
        "one confirmation deletes once"
    );
}

#[test]
fn deleting_the_active_session_moves_to_another_one() {
    let (mut app, recorder) = demo();
    let active = app.active.unwrap();
    cat(&mut app, CatalogMsg::Delete(active));
    cat(&mut app, CatalogMsg::ConfirmDelete);
    let sent = recorder.take();
    action_status(
        &mut app,
        &sent[0],
        IntentStatus::Completed(IntentReply::SessionDeleted(active, Replayed::No)),
    );
    assert!(app.active.is_some_and(|now| now != active));
}

#[test]
fn failed_change_becomes_the_notice() {
    let (mut app, recorder) = demo();
    let session = app.model.list.sessions[0].id;
    cat(&mut app, CatalogMsg::Archive(session));
    let request = recorder.take().remove(0);
    action_status(
        &mut app,
        &request,
        IntentStatus::Failed(IntentFailure::NotConnected),
    );
    let notice = app.notices.latest_text().unwrap_or_default();
    assert!(notice.starts_with("Session not archived"), "{notice}");
}

#[test]
fn search_submit_asks_every_ready_master_including_archived() {
    let (model, other) = two_masters();
    let (mut app, recorder) = app_with(model);
    drop(app.update(Message::SearchChanged(" deploy ".into())));
    assert!(recorder.intents().is_empty(), "typing only filters locally");
    cat(&mut app, CatalogMsg::SearchSubmit);
    let sent = recorder.take();
    let masters: Vec<_> = sent.iter().map(|(_, i)| i.master()).collect();
    assert_eq!(masters.len(), 2);
    assert!(masters.contains(&other));
    assert!(sent.iter().all(|(_, i)| matches!(
        i,
        Intent::Read(ReadRequest::SearchSessions {
            query,
            include_archived: IncludeArchived::Yes,
            project: None,
            ..
        }) if query == "deploy"
    )));
    let hit = renamed(&app.model.list.sessions[0], 0x41, "Old deploy");
    let at = sent.iter().position(|(_, i)| i.master() == hit.id.master());
    let Intent::Read(read) = &sent[at.unwrap()].1 else {
        panic!("expected search read")
    };
    read_reply(
        &mut app,
        read.clone(),
        Ok(IntentReply::Sessions {
            rows: vec![hit.clone()],
            next: None,
        }),
    );
    let found: Vec<_> = app.catalog.results_for(" deploy").map(|r| r.id).collect();
    assert_eq!(found, vec![hit.id]);
    assert_eq!(app.catalog.results_for("other").count(), 0);
}

#[test]
fn empty_search_submit_sends_nothing() {
    let (mut app, recorder) = demo();
    drop(app.update(Message::SearchChanged("   ".into())));
    cat(&mut app, CatalogMsg::SearchSubmit);
    assert!(recorder.intents().is_empty());
}

#[test]
fn projects_management_opens_its_add_project_child_and_gets_focus_back() {
    use crate::projects::wizard::{Kind, WizardMsg};
    use crate::wizard::Nav;

    let (mut app, recorder) = demo();
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Open));
    let parent = app.layers.focus_key().unwrap();
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::AddProject));
    let child = app.layers.focus_key().unwrap();
    assert_ne!(child, parent);
    assert_eq!(app.layers.wizard().unwrap().kind, Kind::Project);
    cat(&mut app, CatalogMsg::Wizard(WizardMsg::Name("web".into())));
    cat(&mut app, CatalogMsg::Wizard(WizardMsg::Nav(Nav::Primary)));
    assert!(recorder.intents().is_empty(), "a path is required");
    cat(
        &mut app,
        CatalogMsg::Wizard(WizardMsg::Folder(" /srv/web ".into())),
    );
    cat(&mut app, CatalogMsg::Wizard(WizardMsg::Nav(Nav::Primary)));
    let sent = recorder.take();
    assert!(matches!(
        sent.as_slice(),
        [(_, Intent::MutateKeyed { mutation: Mutation::RegisterProject { name, repo_path, .. }, .. })]
            if name == "web" && repo_path == "/srv/web"
    ));
    let project = app.model.list.projects[0].clone();
    reply(
        &mut app,
        sent[0].0,
        IntentReply::Project(project, Replayed::No),
    );
    assert!(app.layers.wizard().is_none());
    assert_eq!(app.layers.focus_key(), Some(parent));
}

#[test]
fn add_project_can_choose_which_master_receives_registration() {
    use crate::projects::wizard::{Kind, WizardMsg};
    use crate::wizard::Nav;

    let (model, other) = two_masters();
    let (mut app, recorder) = app_with(model);
    cat(&mut app, CatalogMsg::Wizard(WizardMsg::Open(Kind::Project)));
    cat(&mut app, CatalogMsg::Wizard(WizardMsg::Master(other)));
    cat(
        &mut app,
        CatalogMsg::Wizard(WizardMsg::Folder("/srv/web".into())),
    );
    cat(&mut app, CatalogMsg::Wizard(WizardMsg::Nav(Nav::Primary)));
    assert!(matches!(
        recorder.intents().as_slice(),
        [Intent::MutateKeyed { mutation: Mutation::RegisterProject { master, .. }, .. }] if *master == other
    ));
}
