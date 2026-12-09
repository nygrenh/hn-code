//! Project, session and settings wizards: validation, phases, recovery.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{demo, reply};
use crate::app::{App, Message};
use crate::projects::wizard::{Kind, Wait, WizardMsg};
use crate::projects::{CatalogMsg, ProfileChoice};
use crate::wizard::Nav;
use client_state::re_exports::{ProfileId, RuleId};
use client_state::view::{
    ApprovalTimeoutChange, ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus,
    Mode, Mutation, ProfileChange, ProfileParams, ProfileView, ProviderView, Q, Replayed,
};

use client_state::view::{RuleMatcher, SessionDetailView, SessionRuleView, ToolEffect};

mod session;
mod states;

pub(super) fn send(app: &mut App, message: WizardMsg) {
    drop(app.update(Message::Catalog(CatalogMsg::Wizard(message))));
}

/// Presses Next until the review shows.
pub(super) fn to_review(app: &mut App) {
    for _ in 0..10 {
        if app.layers.wizard().is_none_or(|w| w.flow.is_last()) {
            return;
        }
        go(app, Nav::Primary);
    }
}

pub(super) fn go(app: &mut App, nav: Nav) {
    send(app, WizardMsg::Nav(nav));
}

pub(super) fn fail(app: &mut App, id: IntentId, failure: IntentFailure) {
    let status = IntentStatus::Failed(failure);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
}

/// Offers one model and every mode, as a master reports them.
pub(super) fn ready(app: &mut App) -> ProfileChoice {
    let master = app.model.masters[0].id;
    let profile = ProfileId::from_bytes([0x51; 16]);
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
    super::seed_offers(app, master);
    ProfileChoice::Profile(profile, "Local model · mock-model".into())
}

#[test]
fn project_wizard_checks_the_folder_names_it_and_registers_once() {
    let (mut app, recorder) = demo();
    send(&mut app, WizardMsg::Open(Kind::Project));
    drop(app.view());
    send(&mut app, WizardMsg::Folder("relative/path".into()));
    go(&mut app, Nav::Primary);
    let w = app.layers.wizard().unwrap();
    assert_eq!(w.flow.current(), 0);
    assert!(app.wizard_folder_issue(w).is_some());
    drop(app.view());
    send(&mut app, WizardMsg::Folder("/master/my-repo".into()));
    go(&mut app, Nav::Primary);
    let w = app.layers.wizard().unwrap();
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
    let next = app.layers.wizard().unwrap();
    assert_eq!(next.kind, Kind::Session);
    assert_eq!(next.project, Some(project.id));
}

#[test]
fn stale_folder_answers_are_ignored() {
    let (mut app, _) = demo();
    send(&mut app, WizardMsg::Open(Kind::Project));
    send(&mut app, WizardMsg::Folder("/master/my-repo".into()));
    app.layers.wizard_mut().unwrap().checking = Some(7);
    let layer = app.layers.wizard_id().unwrap();
    send(
        &mut app,
        WizardMsg::FolderChecked(
            layer,
            6,
            Err(crate::projects::wizard::FolderCheckError::Read),
        ),
    );
    assert!(app.layers.wizard().unwrap().folder_error.is_none());
    let gone = Err(crate::projects::wizard::FolderCheckError::Missing);
    send(&mut app, WizardMsg::FolderChecked(layer, 7, gone));
    let w = app.layers.wizard().unwrap();
    assert!(w.checking.is_none() && w.folder_error.is_some());
    send(&mut app, WizardMsg::Close);
    go(&mut app, Nav::Discard);
    send(&mut app, WizardMsg::FolderChecked(layer, 7, Ok(())));
    assert!(app.layers.wizard().is_none());
}

#[test]
fn settings_wizard_blocks_a_no_op_and_sends_only_the_changed_fields() {
    let (mut app, recorder) = demo();
    ready(&mut app);
    let session = app.active.unwrap();
    send(&mut app, WizardMsg::Open(Kind::Settings(session)));
    recorder.take();
    to_review(&mut app);
    let w = app.layers.wizard().unwrap();
    assert_eq!(
        app.wizard_blocked(w).as_deref(),
        Some("Nothing changed yet")
    );
    go(&mut app, Nav::Primary);
    assert!(recorder.take().is_empty());
    send(&mut app, WizardMsg::Wait(Wait::Seconds));
    send(&mut app, WizardMsg::WaitSeconds("bad".into()));
    let w = app.layers.wizard().unwrap();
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

fn detail_with(
    app: &App,
    session: Q<client_state::re_exports::SessionId>,
    rules: Vec<SessionRuleView>,
) -> IntentReply {
    IntentReply::SessionDetail(Box::new(SessionDetailView {
        row: app.model.row(session).unwrap().clone(),
        mode: Mode::Ask,
        default_profile: None,
        active_leaf: None,
        allow_rules: rules,
    }))
}

fn read_id(recorder: &super::Recorder) -> IntentId {
    let sent = recorder.take();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(matches!(sent[0].1, Intent::Read(_)));
    sent[0].0
}

#[test]
fn settings_wizard_lists_existing_rules_and_removes_the_marked_ones() {
    let (mut app, recorder) = demo();
    ready(&mut app);
    let session = app.active.unwrap();
    send(&mut app, WizardMsg::Open(Kind::Settings(session)));
    let id = read_id(&recorder);
    let keep = RuleId::from_bytes([1; 16]);
    let drop_it = RuleId::from_bytes([2; 16]);
    let rule = |id| SessionRuleView {
        id,
        tool: "*".into(),
        effect: ToolEffect::RunProcess,
        matcher: Some(RuleMatcher::Any),
    };
    let detail = detail_with(&app, session, vec![rule(keep), rule(drop_it)]);
    reply(&mut app, id, detail);
    for _ in 0..2 {
        go(&mut app, Nav::Primary);
    }
    drop(app.view());
    send(&mut app, WizardMsg::RuleToggle(drop_it));
    drop(app.view());
    to_review(&mut app);
    drop(app.view());
    go(&mut app, Nav::Primary);
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    assert!(matches!(
        &sent[0].1,
        Intent::Mutate(Mutation::SetPolicy { remove_rules, .. }) if *remove_rules == vec![drop_it]
    ));
}

#[test]
fn a_failed_rules_read_shows_and_can_be_retried() {
    let (mut app, recorder) = demo();
    let session = app.active.unwrap();
    send(&mut app, WizardMsg::Open(Kind::Settings(session)));
    let id = read_id(&recorder);
    fail(&mut app, id, IntentFailure::Timeout);
    assert!(app.layers.wizard().unwrap().rules_failed);
    send(&mut app, WizardMsg::ReloadRules);
    assert!(!app.layers.wizard().unwrap().rules_failed);
    assert_eq!(recorder.take().len(), 1);
}
