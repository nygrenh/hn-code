//! Session wizard: phases, partial commit, retry and leaving.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::{fail, go, ready, send};
use crate::app::App;
use crate::projects::wizard::{Kind, Leave, Preset, WizardMsg};
use crate::tests::catalog::{Recorder, demo, renamed, reply};
use crate::wizard::{Nav, Submission};
use client_state::view::{Intent, IntentFailure, IntentId, IntentReply, Mode, Mutation, Replayed};
use std::sync::Arc;

/// A session wizard for the demo's first project, on the review page.
fn at_review(app: &mut App) {
    let profile = ready(app);
    let project = app.model.list.projects[0].id;
    send(app, WizardMsg::Open(Kind::Session));
    send(app, WizardMsg::Project(project));
    send(app, WizardMsg::Profile(profile));
    for _ in 0..5 {
        go(app, Nav::Primary);
    }
    assert!(app.catalog.wizard.as_ref().unwrap().flow.is_last());
}

/// A session wizard adding a new project, on the review page.
fn adding_review(app: &mut App) {
    let profile = ready(app);
    send(app, WizardMsg::Open(Kind::Session));
    send(app, WizardMsg::AddProject);
    send(app, WizardMsg::Folder("/master/fresh".into()));
    send(app, WizardMsg::Profile(profile));
    for _ in 0..5 {
        go(app, Nav::Primary);
    }
    assert!(app.catalog.wizard.as_ref().unwrap().flow.is_last());
}

fn only(recorder: &Arc<Recorder>) -> (IntentId, Intent) {
    let mut sent = recorder.take();
    assert_eq!(sent.len(), 1, "{sent:?}");
    sent.remove(0)
}

#[test]
fn partial_commit_retry_resumes_at_the_failed_phase_only() {
    let (mut app, recorder) = demo();
    adding_review(&mut app);
    go(&mut app, Nav::Primary);
    let (id, intent) = only(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::RegisterProject { .. })
    ));
    let project = app.model.list.projects[0].clone();
    reply(
        &mut app,
        id,
        IntentReply::Project(project.clone(), Replayed::No),
    );
    let (id, intent) = only(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::CreateSession { project: p, .. }) if p == project.id
    ));
    fail(&mut app, id, IntentFailure::NotConnected);
    let w = app.catalog.wizard.as_ref().unwrap();
    assert_eq!(w.flow.submission.failed(), Some(1));
    assert!(w.registered.is_some());
    drop(app.view());
    go(&mut app, Nav::Primary);
    let (id, intent) = only(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::CreateSession { .. })
    ));
    let row = app.model.list.sessions[0].clone();
    reply(
        &mut app,
        id,
        IntentReply::Session(row.clone(), Replayed::No),
    );
    let w = app.catalog.wizard.as_ref().unwrap();
    assert!(matches!(w.flow.submission, Submission::Done));
    drop(app.view());
    go(&mut app, Nav::Primary);
    assert!(app.catalog.wizard.is_none());
    assert_eq!(app.active, Some(row.id));
}

#[test]
fn permissions_are_applied_in_a_third_phase() {
    let (mut app, recorder) = demo();
    let profile = ready(&mut app);
    let project = app.model.list.projects[0].id;
    send(&mut app, WizardMsg::Open(Kind::Session));
    send(&mut app, WizardMsg::Project(project));
    send(&mut app, WizardMsg::Profile(profile));
    send(&mut app, WizardMsg::Mode(Mode::Agent));
    send(&mut app, WizardMsg::Preset(Preset::Edits));
    for _ in 0..5 {
        go(&mut app, Nav::Primary);
    }
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    let row = app.model.list.sessions[0].clone();
    reply(
        &mut app,
        id,
        IntentReply::Session(row.clone(), Replayed::No),
    );
    let (_, intent) = only(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::SetPolicy { session, add_rules, .. })
            if session == row.id && add_rules.len() == 2
    ));
}

#[test]
fn cancel_after_partial_commit_asks_and_can_remove_what_exists() {
    let (mut app, recorder) = demo();
    adding_review(&mut app);
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    let project = app.model.list.projects[0].clone();
    reply(
        &mut app,
        id,
        IntentReply::Project(project.clone(), Replayed::No),
    );
    let (id, _) = only(&recorder);
    fail(&mut app, id, IntentFailure::NotConnected);
    go(&mut app, Nav::Cancel);
    assert!(app.catalog.wizard.as_ref().unwrap().leaving);
    drop(app.view());
    go(&mut app, Nav::Esc);
    assert!(!app.catalog.wizard.as_ref().unwrap().leaving);
    go(&mut app, Nav::Cancel);
    send(&mut app, WizardMsg::Leave(Leave::Remove));
    assert!(app.catalog.wizard.is_none());
    let (_, intent) = only(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::ArchiveProject { project: p }) if p == project.id
    ));
}

#[test]
fn keeping_after_partial_commit_removes_nothing() {
    let (mut app, recorder) = demo();
    adding_review(&mut app);
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    let project = app.model.list.projects[0].clone();
    reply(&mut app, id, IntentReply::Project(project, Replayed::No));
    recorder.take();
    send(&mut app, WizardMsg::Close);
    send(&mut app, WizardMsg::Leave(Leave::Keep));
    assert!(app.catalog.wizard.is_none());
    assert!(recorder.take().is_empty());
}

#[test]
fn closing_while_pending_ignores_the_late_reply_and_never_double_submits() {
    let (mut app, recorder) = demo();
    at_review(&mut app);
    go(&mut app, Nav::Primary);
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    go(&mut app, Nav::Esc);
    assert!(app.catalog.wizard.as_ref().unwrap().leaving);
    go(&mut app, Nav::Esc);
    assert!(!app.catalog.wizard.as_ref().unwrap().leaving);
    send(&mut app, WizardMsg::Close);
    send(&mut app, WizardMsg::Leave(Leave::Keep));
    assert!(app.catalog.wizard.is_none() && app.notice.is_some());
    let before = app.active;
    let row = app.model.list.sessions[0].clone();
    reply(&mut app, id, IntentReply::Session(row, Replayed::No));
    assert!(app.catalog.wizard.is_none());
    assert_eq!(app.active, before);
    assert!(recorder.take().is_empty());
}

/// The read an unsure retry sends instead of a second request.
fn only_read(recorder: &Arc<Recorder>) -> IntentId {
    let (id, intent) = only(recorder);
    assert!(matches!(intent, Intent::Read(_)), "{intent:?}");
    id
}

fn sessions(rows: Vec<client_state::view::SessionRow>) -> IntentReply {
    IntentReply::Sessions { rows, next: None }
}

#[test]
fn an_unsure_create_waits_for_the_read_and_adopts_what_it_finds() {
    let (mut app, recorder) = demo();
    at_review(&mut app);
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    fail(&mut app, id, IntentFailure::Timeout);
    assert!(app.catalog.wizard.as_ref().unwrap().uncertain);
    go(&mut app, Nav::Primary);
    let read = only_read(&recorder);
    drop(app.view());
    // Nothing else goes out while the answer is outstanding.
    go(&mut app, Nav::Primary);
    assert!(recorder.take().is_empty());
    let known = app.model.list.sessions[0].clone();
    let found = renamed(&known, 0x77, "Made while waiting");
    reply(&mut app, read, sessions(vec![known, found.clone()]));
    assert!(recorder.take().is_empty());
    let w = app.catalog.wizard.as_ref().unwrap();
    assert!(matches!(w.flow.submission, Submission::Done));
    assert_eq!(w.created, Some(found.id));
}

#[test]
fn an_unsure_create_sends_again_only_when_the_read_finds_nothing() {
    let (mut app, recorder) = demo();
    at_review(&mut app);
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    fail(&mut app, id, IntentFailure::Timeout);
    go(&mut app, Nav::Primary);
    let read = only_read(&recorder);
    let known = app.model.list.sessions[0].clone();
    reply(&mut app, read, sessions(vec![known]));
    let (_, intent) = only(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::CreateSession { .. })
    ));
}

#[test]
fn a_failed_check_keeps_the_phase_failed_without_sending() {
    let (mut app, recorder) = demo();
    at_review(&mut app);
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    fail(&mut app, id, IntentFailure::Timeout);
    go(&mut app, Nav::Primary);
    let read = only_read(&recorder);
    fail(&mut app, read, IntentFailure::Timeout);
    let w = app.catalog.wizard.as_ref().unwrap();
    assert!(w.uncertain && w.flow.submission.failed().is_some());
    assert!(recorder.take().is_empty());
}

#[test]
fn an_unsure_register_adopts_the_project_from_the_read() {
    let (mut app, recorder) = demo();
    adding_review(&mut app);
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    fail(&mut app, id, IntentFailure::ConnectionLost);
    go(&mut app, Nav::Primary);
    let read = only_read(&recorder);
    let mut project = app.model.list.projects[0].clone();
    project.repo_path = "/master/fresh".into();
    reply(&mut app, read, IntentReply::Projects(vec![project.clone()]));
    let (_, intent) = only(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::CreateSession { project: p, .. }) if p == project.id
    ));
}

#[test]
fn an_unsure_policy_phase_sends_only_the_rules_the_session_lacks() {
    use client_state::re_exports::RuleId;
    use client_state::view::{RuleMatcher, SessionDetailView, SessionRuleView, ToolEffect};
    let (mut app, recorder) = demo();
    let profile = ready(&mut app);
    let project = app.model.list.projects[0].id;
    send(&mut app, WizardMsg::Open(Kind::Session));
    send(&mut app, WizardMsg::Project(project));
    send(&mut app, WizardMsg::Profile(profile));
    send(&mut app, WizardMsg::Mode(Mode::Agent));
    send(&mut app, WizardMsg::Preset(Preset::Edits));
    for _ in 0..6 {
        go(&mut app, Nav::Primary);
    }
    let (id, _) = only(&recorder);
    let row = app.model.list.sessions[0].clone();
    reply(
        &mut app,
        id,
        IntentReply::Session(row.clone(), Replayed::No),
    );
    let (id, _) = only(&recorder);
    fail(&mut app, id, IntentFailure::Timeout);
    go(&mut app, Nav::Primary);
    let read = only_read(&recorder);
    let has_read = SessionRuleView {
        id: RuleId::from_bytes([1; 16]),
        tool: "*".into(),
        effect: ToolEffect::ReadWorkspace,
        matcher: Some(RuleMatcher::Any),
    };
    let detail = SessionDetailView {
        row,
        mode: Mode::Agent,
        default_profile: None,
        active_leaf: None,
        allow_rules: vec![has_read],
    };
    reply(&mut app, read, IntentReply::SessionDetail(Box::new(detail)));
    let (_, intent) = only(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::SetPolicy { add_rules, .. })
            if add_rules.len() == 1 && add_rules[0].effect == client_state::view::ToolEffect::WriteWorkspace
    ));
}

#[test]
fn runtime_stop_marks_the_phase_unsure_without_a_blind_retry() {
    let (mut app, recorder) = demo();
    at_review(&mut app);
    go(&mut app, Nav::Primary);
    assert_eq!(recorder.take().len(), 1);
    drop(app.update(crate::app::Message::RuntimeStopped));
    let w = app.catalog.wizard.as_ref().unwrap();
    assert!(w.uncertain && w.flow.submission.failed().is_some());
    go(&mut app, Nav::Primary);
    assert!(recorder.take().is_empty());
    assert!(
        app.catalog
            .wizard
            .as_ref()
            .unwrap()
            .flow
            .submission
            .failed()
            .is_some()
    );
}
