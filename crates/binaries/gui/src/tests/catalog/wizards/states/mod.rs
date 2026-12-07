//! Loading, failed and empty states, the model detour and view smoke tests.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{go, ready, send};
use crate::app::App;
use crate::projects::wizard::{Kind, Preset, WizardMsg};
use crate::tests::catalog::demo;
use crate::wizard::Nav;
use client_state::view::Mode;

fn model_page(app: &mut App) {
    let project = app.model.list.projects[0].id;
    send(app, WizardMsg::Open(Kind::Session));
    send(app, WizardMsg::Project(project));
    go(app, Nav::Primary);
}

fn blocked(app: &App) -> String {
    let w = app.catalog.wizard.as_ref().unwrap();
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
    send(&mut app, WizardMsg::AddProject);
    send(&mut app, WizardMsg::Folder("/master/draft".into()));
    go(&mut app, Nav::Primary);
    send(&mut app, WizardMsg::AddModel);
    let w = app.catalog.wizard.as_ref().unwrap();
    assert!(w.away && app.profiles.is_some());
    let added = ready(&mut app);
    app.profiles = None;
    let w = app.catalog.wizard.as_ref().unwrap();
    assert_eq!(w.folder, "/master/draft");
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
        for _ in 0..kind.pages().len() {
            drop(app.view());
            go(&mut app, Nav::Primary);
        }
        app.catalog.wizard = None;
    }
}

#[test]
fn a_preselected_project_skips_the_project_step_and_pages_split_the_questions() {
    use crate::projects::wizard::Page;
    let (mut app, _) = demo();
    send(&mut app, WizardMsg::Open(Kind::Session));
    let w = app.catalog.wizard.as_ref().unwrap();
    if w.project.is_some() {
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
    assert!(app.catalog.wizard.as_ref().unwrap().rule_error.is_some());
    send(&mut app, WizardMsg::RuleText("cargo test".into()));
    send(&mut app, WizardMsg::RuleAdd);
    assert_eq!(app.catalog.wizard.as_ref().unwrap().rules.len(), 1);
    send(&mut app, WizardMsg::RuleRemove(0));
    assert!(app.catalog.wizard.as_ref().unwrap().rules.is_empty());
}
