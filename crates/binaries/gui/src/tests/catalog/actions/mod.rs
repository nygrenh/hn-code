//! Session management, search and project registration produce their intents.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{
    IncludeArchived, Intent, IntentFailure, IntentReply, IntentStatus, Mutation, ReadRequest,
    Replayed,
};

use crate::app::Message;
use crate::projects::{CatalogMsg, DialogMsg, MAX_TRACKED};

use super::{app_with, cat, demo, renamed, reply, two_masters};

#[test]
fn new_session_button_creates_a_session_in_its_project_and_selects_the_reply() {
    let (mut app, recorder) = demo();
    let project = app.model.list.projects[1].id;
    cat(&mut app, CatalogMsg::NewSession(project));
    let sent = recorder.take();
    assert_eq!(
        sent.iter().map(|(_, i)| i).collect::<Vec<_>>(),
        vec![&Intent::Mutate(Mutation::CreateSession {
            project,
            title: None,
            policy: None,
        })]
    );
    let created = renamed(&app.model.list.sessions[2], 0x40, "");
    reply(
        &mut app,
        sent[0].0,
        IntentReply::Session(created.clone(), Replayed::No),
    );
    assert_eq!(app.active, Some(created.id));
}

#[test]
fn rename_sends_the_trimmed_title_and_an_empty_one_sends_nothing() {
    let (mut app, recorder) = demo();
    let session = app.model.list.sessions[1].id;
    cat(&mut app, CatalogMsg::StartRename(session));
    assert_eq!(
        app.catalog.rename.as_ref().map(|(_, t)| t.as_str()),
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
    assert!(app.catalog.rename.is_none());
}

#[test]
fn archive_and_unarchive_send_their_mutations_and_close_the_menu() {
    let (mut app, recorder) = demo();
    let session = app.model.list.sessions[0].id;
    cat(&mut app, CatalogMsg::Menu(session));
    assert_eq!(app.catalog.menu, Some(session));
    cat(&mut app, CatalogMsg::Archive(session));
    assert!(app.catalog.menu.is_none());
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
    assert_eq!(app.catalog.confirm_delete, Some(session));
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
    reply(
        &mut app,
        sent[0].0,
        IntentReply::SessionDeleted(active, Replayed::No),
    );
    assert!(app.active.is_some_and(|now| now != active));
}

#[test]
fn failed_change_becomes_the_notice() {
    let (mut app, recorder) = demo();
    let session = app.model.list.sessions[0].id;
    cat(&mut app, CatalogMsg::Archive(session));
    let (id, _) = recorder.take().remove(0);
    let status = IntentStatus::Failed(IntentFailure::NotConnected);
    drop(
        app.update(Message::Client(client_state::view::ClientEvent::Intent {
            id,
            status,
        })),
    );
    let notice = app.notice.clone().unwrap_or_default();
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
    reply(
        &mut app,
        sent[at.unwrap()].0,
        IntentReply::Sessions {
            rows: vec![hit.clone()],
            next: None,
        },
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
fn register_dialog_sends_register_project_only_when_complete() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Open));
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Name("web".into())));
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Register));
    assert!(recorder.intents().is_empty(), "a path is required");
    cat(
        &mut app,
        CatalogMsg::Dialog(DialogMsg::Path(" /srv/web ".into())),
    );
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Register));
    let sent = recorder.take();
    assert_eq!(
        sent.iter().map(|(_, i)| i).collect::<Vec<_>>(),
        vec![&Intent::Mutate(Mutation::RegisterProject {
            master,
            name: "web".into(),
            repo_path: "/srv/web".into(),
            default_branch: None,
        })]
    );
    let project = app.model.list.projects[0].clone();
    reply(
        &mut app,
        sent[0].0,
        IntentReply::Project(project, Replayed::No),
    );
    let dialog = app.catalog.dialog.clone().unwrap();
    assert!(dialog.name.is_empty() && dialog.path.is_empty());
}

#[test]
fn register_needs_a_chosen_master_when_several_are_registered() {
    let (model, other) = two_masters();
    let (mut app, recorder) = app_with(model);
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Open));
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Name("web".into())));
    cat(
        &mut app,
        CatalogMsg::Dialog(DialogMsg::Path("/srv/web".into())),
    );
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Register));
    assert!(recorder.intents().is_empty());
    let choice = crate::projects::MasterChoice(other, "server".into());
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Master(choice)));
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Register));
    assert!(matches!(
        recorder.intents().as_slice(),
        [Intent::Mutate(Mutation::RegisterProject { master, .. })] if *master == other
    ));
}

#[test]
fn tracked_catalog_intents_are_bounded() {
    let (mut app, _recorder) = demo();
    let session = app.model.list.sessions[0].id;
    for _ in 0..=MAX_TRACKED {
        cat(&mut app, CatalogMsg::Archive(session));
    }
    assert_eq!(app.catalog.tracked.len(), MAX_TRACKED);
}
