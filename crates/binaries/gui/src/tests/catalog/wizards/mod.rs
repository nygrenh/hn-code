//! Project, session and settings wizards: validation, phases, recovery.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{demo, reply};
use crate::app::{App, Message};
use crate::projects::wizard::{Kind, Wait, WizardMsg};
use crate::projects::{CatalogMsg, ProfileChoice};
use crate::wizard::Nav;
use client_state::re_exports::ProfileId;
use client_state::view::{
    ApprovalTimeoutChange, ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus,
    Mode, Mutation, ProfileChange, ProfileParams, ProfileView, ProviderView, Q, Replayed,
};

mod session;
mod states;

pub(super) fn send(app: &mut App, message: WizardMsg) {
    drop(app.update(Message::Catalog(CatalogMsg::Wizard(message))));
}

pub(super) fn go(app: &mut App, nav: Nav) {
    send(app, WizardMsg::Nav(nav));
}

pub(super) fn fail(app: &mut App, id: IntentId, failure: IntentFailure) {
    let status = IntentStatus::Failed(failure);
    drop(app.update(Message::Client(ClientEvent::Intent { id, status })));
}

/// Offers one model and every mode, as a master reports them.
pub(super) fn ready(app: &mut App) -> ProfileChoice {
    let master = app.model.masters[0].id;
    let profile = ProfileId::from_bytes([0x51; 16]);
    app.catalog.tracked.clear();
    app.catalog.requested.insert(master);
    let offers = app.catalog.offers.entry(master).or_default();
    offers.modes = vec![Mode::Ask, Mode::Plan, Mode::Agent];
    offers.profiles = vec![ProfileView {
        id: Q::new(master, profile),
        name: "Local model".into(),
        model: "mock-model".into(),
        provider: ProviderView::OpenAi,
        base_url: None,
        params: ProfileParams::default(),
        has_secret: true,
        revision: 1,
    }];
    ProfileChoice::Profile(profile, "Local model · mock-model".into())
}

#[test]
fn project_wizard_checks_the_folder_names_it_and_registers_once() {
    let (mut app, recorder) = demo();
    send(&mut app, WizardMsg::Open(Kind::Project));
    drop(app.view());
    send(&mut app, WizardMsg::Folder("relative/path".into()));
    go(&mut app, Nav::Primary);
    let w = app.catalog.wizard.as_ref().unwrap();
    assert_eq!(w.flow.current(), 0);
    assert!(app.wizard_folder_issue(w).is_some());
    drop(app.view());
    send(&mut app, WizardMsg::Folder("/master/my-repo".into()));
    go(&mut app, Nav::Primary);
    let w = app.catalog.wizard.as_ref().unwrap();
    assert_eq!(w.name_shown(), "my-repo");
    go(&mut app, Nav::Primary);
    drop(app.view());
    assert!(recorder.take().is_empty());
    go(&mut app, Nav::Primary);
    go(&mut app, Nav::Primary);
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    assert!(matches!(
        &sent[0].1,
        Intent::Mutate(Mutation::RegisterProject { name, repo_path, .. })
            if name == "my-repo" && repo_path == "/master/my-repo"
    ));
    let project = app.model.list.projects[0].clone();
    reply(
        &mut app,
        sent[0].0,
        IntentReply::Project(project.clone(), Replayed::No),
    );
    drop(app.view());
    go(&mut app, Nav::Primary);
    let next = app.catalog.wizard.as_ref().unwrap();
    assert_eq!(next.kind, Kind::Session);
    assert_eq!(next.project, Some(project.id));
}

#[test]
fn stale_folder_answers_are_ignored() {
    let (mut app, _) = demo();
    send(&mut app, WizardMsg::Open(Kind::Project));
    send(&mut app, WizardMsg::Folder("/master/my-repo".into()));
    app.catalog.wizard.as_mut().unwrap().checking = Some(7);
    send(&mut app, WizardMsg::FolderChecked(6, Err("old".into())));
    assert!(app.catalog.wizard.as_ref().unwrap().folder_error.is_none());
    let gone = Err("That folder does not exist".to_owned());
    send(&mut app, WizardMsg::FolderChecked(7, gone));
    let w = app.catalog.wizard.as_ref().unwrap();
    assert!(w.checking.is_none() && w.folder_error.is_some());
    send(&mut app, WizardMsg::Close);
    go(&mut app, Nav::Discard);
    send(&mut app, WizardMsg::FolderChecked(7, Ok(())));
    assert!(app.catalog.wizard.is_none());
}

#[test]
fn settings_wizard_blocks_a_no_op_and_sends_only_the_changed_fields() {
    let (mut app, recorder) = demo();
    ready(&mut app);
    let session = app.active.unwrap();
    send(&mut app, WizardMsg::Open(Kind::Settings(session)));
    for _ in 0..3 {
        go(&mut app, Nav::Primary);
    }
    let w = app.catalog.wizard.as_ref().unwrap();
    assert_eq!(
        app.wizard_blocked(w).as_deref(),
        Some("Nothing changed yet")
    );
    go(&mut app, Nav::Primary);
    assert!(recorder.take().is_empty());
    send(&mut app, WizardMsg::Wait(Wait::Seconds));
    send(&mut app, WizardMsg::WaitSeconds("bad".into()));
    let w = app.catalog.wizard.as_ref().unwrap();
    assert!(app.wizard_blocked(w).is_some());
    send(&mut app, WizardMsg::WaitSeconds("60".into()));
    drop(app.view());
    go(&mut app, Nav::Primary);
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].1,
        Intent::Mutate(Mutation::SetPolicy {
            session,
            mode: None,
            default_profile: ProfileChange::Keep,
            add_rules: vec![],
            remove_rules: vec![],
            approval_timeout: ApprovalTimeoutChange::Seconds(60),
        })
    );
}
