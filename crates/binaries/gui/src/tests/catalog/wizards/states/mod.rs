//! Loading, failed and empty states, the model detour and view smoke tests.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{ready, send};
use crate::app::App;
use crate::projects::wizard::{Kind, Preset, WizardMsg};
use crate::tests::catalog::demo;
use client_state::view::Mode;

fn model_page(app: &mut App) {
    let project = app.model.list.projects[0].id;
    send(app, WizardMsg::Open(Kind::Session));
    send(app, WizardMsg::Project(project));
    app.layers.wizard_mut().unwrap().flow.show(1);
}

fn blocked(app: &App) -> String {
    let w = app.layers.wizard().unwrap();
    app.wizard_blocked(w).unwrap_or_default()
}

#[test]
fn model_step_distinguishes_loading_failed_and_empty() {
    let (mut app, _) = demo();
    let master = app.model.masters[0].id;
    app.catalog.requested.remove(&master);
    model_page(&mut app);
    assert!(blocked(&app).starts_with("Reading your models"));
    drop(app.view());
    super::super::read_reply(
        &mut app,
        client_state::view::ReadRequest::ListProfiles(master),
        Err(client_state::view::IntentFailure::Timeout),
    );
    assert!(blocked(&app).starts_with("Could not read"));
    drop(app.view());
    super::super::read_reply(
        &mut app,
        client_state::view::ReadRequest::ListProfiles(master),
        Ok(client_state::view::IntentReply::Profiles {
            profiles: vec![],
            title_profile: None,
        }),
    );
    app.catalog.requested.insert(master);
    assert_eq!(blocked(&app), "Add a model to continue");
    drop(app.view());
}

#[test]
fn adding_a_model_keeps_the_draft_and_selects_the_new_model() {
    let (mut app, _) = demo();
    let master = app.model.masters[0].id;
    app.catalog.requested.insert(master);
    app.catalog.offers.entry(master).or_default().modes = vec![Mode::Ask];
    super::super::seed_offers(&mut app, master);
    send(&mut app, WizardMsg::Open(Kind::Session));
    let project = app.model.list.projects[0].id;
    send(&mut app, WizardMsg::Project(project));
    app.layers.wizard_mut().unwrap().flow.show(1);
    send(&mut app, WizardMsg::Title("draft".into()));
    send(&mut app, WizardMsg::AddModel);
    assert_eq!(app.layers.profile_parent(), app.layers.wizard_id());
    let added = ready(&mut app);
    app.layers.set_profiles(None);
    let w = app.layers.wizard().unwrap();
    assert_eq!(w.inputs().title, "draft");
    assert_eq!(w.flow.current(), 1);
    assert_eq!(app.wizard_profile(w), Some(added));
    drop(app.view());
}

#[test]
fn every_page_of_every_wizard_draws() {
    let (mut app, _) = demo();
    ready(&mut app);
    let session = app.active.unwrap();
    for kind in [Kind::Project, Kind::Session, Kind::Settings(session)] {
        send(&mut app, WizardMsg::Open(kind));
        send(&mut app, WizardMsg::Preset(Preset::Custom));
        for index in 0..kind.pages().len().max(1) {
            app.layers.wizard_mut().unwrap().flow.show(index);
            drop(app.view());
        }
        app.layers.set_wizard(None);
    }
}

#[test]
fn a_preselected_project_skips_the_project_step_and_pages_split_the_questions() {
    use crate::projects::wizard::Page;
    let (mut app, _) = demo();
    send(&mut app, WizardMsg::Open(Kind::Session));
    let w = app.layers.wizard().unwrap();
    if w.inputs().project.is_some() {
        assert_eq!(w.page(), Page::Model);
    }
    assert!(Kind::Session.pages().contains(&Page::Wait));
    assert!(Kind::Session.pages().contains(&Page::Permissions));
}

#[test]
fn custom_rules_are_validated_before_they_are_added() {
    let (mut app, _) = demo();
    send(&mut app, WizardMsg::Open(Kind::Session));
    send(&mut app, WizardMsg::RuleAdd);
    assert!(app.layers.wizard().unwrap().rule_error.is_some());
    send(&mut app, WizardMsg::RuleText("cargo test".into()));
    send(&mut app, WizardMsg::RuleAdd);
    assert_eq!(app.layers.wizard().unwrap().inputs().rules.len(), 1);
    send(&mut app, WizardMsg::RuleRemove(0));
    assert!(app.layers.wizard().unwrap().inputs().rules.is_empty());
}

#[test]
fn replacing_a_wizard_removes_its_profile_child_and_invalidates_the_return_target() {
    let (mut app, _) = demo();
    send(&mut app, WizardMsg::Open(Kind::Session));
    let parent = app.layers.focus_key().unwrap();
    send(&mut app, WizardMsg::AddModel);
    assert_eq!(app.layers.profile_parent(), Some(parent));
    app.layers.set_wizard(None);
    send(&mut app, WizardMsg::Open(Kind::Project));
    assert_ne!(app.layers.focus_key(), Some(parent));
    assert!(app.layers.profiles().is_none());
    assert!(app.layers.wizard_at(parent).is_none());
    assert_eq!(app.layers.wizard().unwrap().kind, Kind::Project);
    app.layers.wizard_mut().unwrap().checking = Some(1);
    send(&mut app, WizardMsg::FolderChecked(parent, 1, Ok(())));
    assert_eq!(app.layers.wizard().unwrap().checking, Some(1));
}
