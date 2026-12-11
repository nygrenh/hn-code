//! Unarchiving a project from the project dialog, against its shown revision.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::ProjectId;
use client_state::view::{
    Intent, IntentFailure, IntentReply, IntentStatus, Mutation, NotFoundEntity, PreconditionView,
    ProjectView, Q, Replayed, RpcCode, RpcFailure, RpcFailureDetail,
};

use crate::app::{App, Message};
use crate::projects::{CatalogMsg, DialogMsg};

use super::{Recorder, action_status, cat, demo};

/// The demo with its first project archived at revision 4, dialog open.
fn archived() -> (App, Arc<Recorder>, ProjectView) {
    let (mut app, recorder) = demo();
    let mut model = (*app.model).clone();
    let project = &mut model.list.projects[0];
    project.archived = true;
    project.revision = 4;
    let project = project.clone();
    drop(app.update(Message::Snapshot(Arc::new(model))));
    cat(&mut app, CatalogMsg::Dialog(DialogMsg::Open));
    drop(app.view());
    recorder.take();
    (app, recorder, project)
}

fn unarchive(app: &mut App, project: &ProjectView) {
    cat(app, CatalogMsg::Dialog(DialogMsg::Unarchive(project.id)));
}

fn rpc(code: RpcCode, detail: RpcFailureDetail) -> RpcFailure {
    RpcFailure {
        code,
        message: "refused".into(),
        retry_after_ms: None,
        detail,
    }
}

fn note(app: &App) -> String {
    app.layers
        .dialog()
        .unwrap()
        .note
        .as_ref()
        .map(|note| note.wording().headline.into_owned())
        .unwrap_or_default()
}

#[test]
fn unarchive_sends_the_shown_revision_and_notes_the_reply() {
    let (mut app, recorder, project) = archived();
    unarchive(&mut app, &project);
    let sent = recorder.take();
    assert_eq!(
        sent.iter().map(|(_, i)| i).collect::<Vec<_>>(),
        vec![&Intent::Mutate(Mutation::UnarchiveProject {
            project: project.id,
            expected_revision: 4,
        })]
    );
    let mut back = project.clone();
    back.archived = false;
    back.revision = 5;
    action_status(
        &mut app,
        &sent[0],
        IntentStatus::Completed(IntentReply::Project(back, Replayed::No)),
    );
    assert_eq!(note(&app), format!("Unarchived {}", project.name));
    assert!(app.notices.is_empty());
}

#[test]
fn a_stale_revision_is_noted_and_the_retry_uses_the_refreshed_one() {
    let (mut app, recorder, project) = archived();
    unarchive(&mut app, &project);
    let request = recorder.take().remove(0);
    let detail = RpcFailureDetail::Precondition(PreconditionView::Revision(6));
    let conflict = IntentFailure::Conflict(rpc(RpcCode::PreconditionFailed, detail));
    action_status(&mut app, &request, IntentStatus::Failed(conflict));
    assert!(note(&app).contains("revision 6"), "{}", note(&app));
    assert!(app.notices.is_empty());

    let mut model = (*app.model).clone();
    model.list.projects[0].revision = 6;
    drop(app.update(Message::Snapshot(Arc::new(model))));
    unarchive(&mut app, &project);
    assert_eq!(
        recorder.intents(),
        vec![Intent::Mutate(Mutation::UnarchiveProject {
            project: project.id,
            expected_revision: 6,
        })]
    );
}

#[test]
fn a_missing_project_becomes_the_notice() {
    let (mut app, recorder, project) = archived();
    unarchive(&mut app, &project);
    let request = recorder.take().remove(0);
    let detail = RpcFailureDetail::NotFound(NotFoundEntity::Project);
    action_status(
        &mut app,
        &request,
        IntentStatus::Failed(IntentFailure::Rejected(rpc(RpcCode::NotFound, detail))),
    );
    let notice = app.notices.latest_text().unwrap_or_default();
    assert!(notice.starts_with("Project not restored"), "{notice}");
}

#[test]
fn an_active_or_unknown_project_is_not_unarchived() {
    let (mut app, recorder) = demo();
    let live = app.model.list.projects[0].clone();
    unarchive(&mut app, &live);
    let mut gone = live;
    gone.id = Q::new(gone.id.master(), ProjectId::from_bytes([0xee; 16]));
    gone.archived = true;
    unarchive(&mut app, &gone);
    assert!(recorder.intents().is_empty());
}
