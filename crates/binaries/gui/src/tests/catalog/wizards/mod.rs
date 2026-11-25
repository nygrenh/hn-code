//! Draft validation, confirmation, exact replies and partial-project recovery.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{demo, reply};
use crate::app::{App, Message};
use crate::projects::wizard::{Kind, Step, WizardMsg};
use crate::projects::{CatalogMsg, ProfileChoice};
use client_state::re_exports::ProfileId;
use client_state::view::{
    ApprovalTimeoutChange, ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus,
    Mode, Mutation, ProfileChange, ProfileParams, ProfileView, ProviderView, Q, Replayed,
};

fn send(app: &mut App, message: WizardMsg) {
    drop(app.update(Message::Catalog(CatalogMsg::Wizard(message))));
}
fn ready(app: &mut App) -> ProfileChoice {
    let master = app.model.masters[0].id;
    let profile = ProfileId::from_bytes([0x51; 16]);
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
    ProfileChoice::Profile(profile, "Local model".into())
}

#[test]
fn confirmation_busy_stale_reply_and_partial_commit_recovery() {
    let (mut app, recorder) = demo();
    let profile = ready(&mut app);
    send(&mut app, WizardMsg::Open(Kind::Project));
    drop(app.view());
    send(&mut app, WizardMsg::Name("Repository".into()));
    send(&mut app, WizardMsg::Path("/master/repository".into()));
    send(&mut app, WizardMsg::Next);
    drop(app.view());
    send(&mut app, WizardMsg::Profile(profile.clone()));
    send(&mut app, WizardMsg::Mode(Mode::Plan));
    send(&mut app, WizardMsg::Next);
    assert_eq!(app.catalog.wizard.as_ref().unwrap().step, Step::Review);
    drop(app.view());
    assert!(recorder.take().is_empty());
    send(&mut app, WizardMsg::Confirm);
    send(&mut app, WizardMsg::Confirm);
    send(&mut app, WizardMsg::Close);
    assert!(app.catalog.wizard.is_some());
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    assert!(matches!(
        sent[0].1,
        Intent::Mutate(Mutation::RegisterProject { .. })
    ));
    let project = app.model.list.projects[0].clone();
    reply(
        &mut app,
        IntentId::new(99999),
        IntentReply::Project(project.clone(), Replayed::No),
    );
    assert!(recorder.take().is_empty());
    reply(
        &mut app,
        sent[0].0,
        IntentReply::Project(project.clone(), Replayed::No),
    );
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    assert!(
        matches!(sent[0].1, Intent::Mutate(Mutation::CreateSession { project: id, policy: Some(policy), .. }) if id == project.id && policy.mode == Mode::Plan && policy.default_profile == profile.profile())
    );
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: sent[0].0,
        status: IntentStatus::Failed(IntentFailure::NotConnected),
    })));
    assert!(
        app.catalog
            .wizard
            .as_ref()
            .unwrap()
            .note
            .as_ref()
            .unwrap()
            .contains("remains registered")
    );
    send(&mut app, WizardMsg::Confirm);
    let sent = recorder.take();
    assert_eq!(sent.len(), 1);
    assert!(matches!(
        sent[0].1,
        Intent::Mutate(Mutation::CreateSession { .. })
    ));
    let row = app.model.list.sessions[0].clone();
    reply(
        &mut app,
        sent[0].0,
        IntentReply::Session(row.clone(), Replayed::No),
    );
    assert!(app.catalog.wizard.is_none());
    assert_eq!(app.active, Some(row.id));
}

#[test]
fn missing_models_and_stale_archived_project_cannot_mutate() {
    let (mut app, recorder) = demo();
    let project = app.model.list.projects[0].id;
    send(&mut app, WizardMsg::Open(Kind::Session));
    send(&mut app, WizardMsg::Project(project));
    send(&mut app, WizardMsg::Next);
    send(&mut app, WizardMsg::Next);
    send(&mut app, WizardMsg::Confirm);
    assert_eq!(app.catalog.wizard.as_ref().unwrap().step, Step::Options);
    assert!(recorder.take().is_empty());
    send(&mut app, WizardMsg::Close);
    ready(&mut app);
    send(&mut app, WizardMsg::Open(Kind::Session));
    send(&mut app, WizardMsg::Project(project));
    send(&mut app, WizardMsg::Next);
    send(&mut app, WizardMsg::Next);
    std::sync::Arc::make_mut(&mut app.model).list.projects[0].archived = true;
    send(&mut app, WizardMsg::Confirm);
    assert!(recorder.take().is_empty());
    assert!(app.catalog.wizard.as_ref().unwrap().note.is_some());
    send(&mut app, WizardMsg::Close);
    assert!(app.catalog.wizard.is_none());
}

#[test]
fn timeout_only_keeps_other_policy_fields_and_noop_never_enqueues() {
    let (mut app, recorder) = demo();
    ready(&mut app);
    let session = app.active.unwrap();
    let overrides = app.turn_overrides(session);
    send(&mut app, WizardMsg::Open(Kind::Settings(session)));
    send(&mut app, WizardMsg::Next);
    send(&mut app, WizardMsg::Confirm);
    assert!(recorder.take().is_empty());
    assert!(
        app.catalog
            .wizard
            .as_ref()
            .unwrap()
            .note
            .as_ref()
            .unwrap()
            .contains("No settings changed")
    );
    send(&mut app, WizardMsg::Back);
    send(&mut app, WizardMsg::Timeout("bad".into()));
    send(&mut app, WizardMsg::Next);
    assert_eq!(app.catalog.wizard.as_ref().unwrap().step, Step::Options);
    send(&mut app, WizardMsg::Timeout("60".into()));
    send(&mut app, WizardMsg::Next);
    drop(app.view());
    send(&mut app, WizardMsg::Confirm);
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
            approval_timeout: ApprovalTimeoutChange::Seconds(60)
        })
    );
    assert_eq!(app.turn_overrides(session), overrides);
}

#[test]
fn first_launch_model_success_offers_session_only_for_onboarding() {
    let (mut app, recorder) = demo();
    ready(&mut app);
    let master = app.model.masters[0].id;
    let profile = app.catalog.offers[&master].profiles[0].clone();
    app.profiles = Some(crate::profiles::ProfileForm {
        master: Some(master),
        first_session: true,
        ..Default::default()
    });
    app.profile_added(master, &profile);
    assert!(app.profiles.as_ref().unwrap().offer_session);
    drop(app.view());
    drop(app.update(Message::Profiles(
        crate::profiles::ProfilesMsg::FirstSession,
    )));
    assert!(app.profiles.is_none());
    assert_eq!(app.catalog.wizard.as_ref().unwrap().master, Some(master));
    assert_eq!(
        app.catalog
            .wizard
            .as_ref()
            .unwrap()
            .profile
            .as_ref()
            .and_then(ProfileChoice::profile),
        Some(*profile.id.id())
    );
    send(&mut app, WizardMsg::Close);
    app.profiles = Some(crate::profiles::ProfileForm::default());
    app.profile_added(master, &profile);
    assert!(!app.profiles.as_ref().unwrap().offer_session);
    assert!(recorder.take().is_empty());
}

#[test]
fn runtime_stop_does_not_offer_a_duplicate_retry_for_uncertain_outcome() {
    let (mut app, recorder) = demo();
    ready(&mut app);
    let project = app.model.list.projects[0].id;
    send(&mut app, WizardMsg::Open(Kind::Session));
    send(&mut app, WizardMsg::Project(project));
    send(&mut app, WizardMsg::Next);
    send(&mut app, WizardMsg::Next);
    send(&mut app, WizardMsg::Confirm);
    assert_eq!(recorder.take().len(), 1);
    drop(app.update(Message::RuntimeStopped));
    send(&mut app, WizardMsg::Confirm);
    assert!(recorder.take().is_empty());
    assert!(app.catalog.wizard.as_ref().unwrap().uncertain);
    send(&mut app, WizardMsg::Close);
    assert!(app.catalog.wizard.is_none());
}
