//! Session creation always acts on exact owners, replies and replay keys.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ItemId, Timestamp};
use client_state::view::{
    Actor, ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, ItemKind,
    ItemState, LaneKind, Mutation, PreconditionView, Q, Replayed, RpcCode, RpcFailure,
    RpcFailureDetail, WorkItemView,
};

use crate::app::{App, Message};
use crate::form::PhaseState;
use crate::projects::wizard::{Kind, Leave, Preset, WizardMsg};
use crate::tests::catalog::{Recorder, demo, renamed, reply};
use crate::wizard::Nav;

use super::{fail, go, ready, send, to_review};

fn at_review(app: &mut App, preset: Preset) {
    let profile = ready(app);
    let project = app.model.list.projects[0].id;
    send(app, WizardMsg::Open(Kind::Session));
    send(app, WizardMsg::Project(project));
    send(app, WizardMsg::Profile(profile));
    send(app, WizardMsg::Preset(preset));
    to_review(app);
    assert!(app.layers.wizard().unwrap().flow.is_last());
}

fn only(recorder: &Arc<Recorder>) -> (IntentId, Intent) {
    let mut sent = recorder.take();
    assert_eq!(sent.len(), 1, "{sent:?}");
    sent.remove(0)
}

fn status(app: &mut App, id: IntentId, status: IntentStatus) {
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
}

fn policy_queued(master: client_state::re_exports::MasterId) -> IntentReply {
    let at = Timestamp::from_unix_millis(0).unwrap();
    IntentReply::Enqueued(
        Box::new(WorkItemView {
            id: Q::new(master, ItemId::from_bytes([7; 16])),
            lane: LaneKind::Turn,
            lane_key: None,
            kind: ItemKind::SetPolicy,
            position: 0,
            state: ItemState::Queued,
            failure_class: None,
            effects: None,
            outcome_message: None,
            ended_by: None,
            revision: 1,
            delivery: None,
            overrides: None,
            preview: String::new(),
            turn: None,
            retry_of: None,
            submitted_by: Actor::Master,
            submitted_at: at,
            last_edited_by: None,
            updated_at: at,
        }),
        Replayed::No,
    )
}

#[test]
fn retry_of_abandoned_create_uses_the_same_key_and_frozen_request() {
    let (mut app, recorder) = demo();
    at_review(&mut app, Preset::Ask);
    send(&mut app, WizardMsg::Title("original".into()));
    go(&mut app, Nav::Primary);
    let (id, intent) = only(&recorder);
    assert!(
        matches!(&intent, Intent::MutateKeyed { mutation: Mutation::CreateSession { title, .. }, .. }
        if title.as_deref() == Some("original"))
    );
    status(&mut app, id, IntentStatus::Uncertain);
    go(&mut app, Nav::Primary);
    assert!(recorder.take().is_empty());

    fail(&mut app, id, IntentFailure::Abandoned);
    send(
        &mut app,
        WizardMsg::Title("do not replay as a different change".into()),
    );
    go(&mut app, Nav::Primary);
    let (retry, request) = only(&recorder);
    assert_ne!(retry, id);
    assert_eq!(request, intent);

    // A reply from the previous runtime intent cannot resolve the retry.
    let row = renamed(&app.model.list.sessions[0], 91, "created");
    reply(
        &mut app,
        id,
        IntentReply::Session(row.clone(), Replayed::Yes),
    );
    assert_ne!(app.active, Some(row.id));
    reply(
        &mut app,
        retry,
        IntentReply::Session(row.clone(), Replayed::Yes),
    );
    assert!(app.layers.wizard().is_none());
    assert_eq!(app.active, Some(row.id));
}

#[test]
fn a_newly_listed_session_never_stands_in_for_the_create_reply() {
    let (mut app, recorder) = demo();
    at_review(&mut app, Preset::Edits);
    go(&mut app, Nav::Primary);
    let (id, intent) = only(&recorder);
    let unrelated = renamed(&app.model.list.sessions[0], 88, "someone else's session");
    reply(
        &mut app,
        id,
        IntentReply::Sessions {
            rows: vec![unrelated.clone()],
            next: None,
        },
    );
    assert!(app.layers.wizard().unwrap().created.is_none());
    assert_ne!(app.active, Some(unrelated.id));
    assert!(recorder.take().is_empty());
    go(&mut app, Nav::Primary);
    assert_eq!(only(&recorder).1, intent);
}

#[test]
fn partial_commit_retries_only_the_policy_without_adopting_other_replies() {
    let (mut app, recorder) = demo();
    at_review(&mut app, Preset::Edits);
    go(&mut app, Nav::Primary);
    let (create, _) = only(&recorder);
    let row = renamed(&app.model.list.sessions[0], 93, "created for this wizard");
    let mut wrong_master = row.clone();
    wrong_master.id = Q::new(
        client_state::re_exports::MasterId::from_bytes([55; 32]),
        *row.id.id(),
    );
    reply(
        &mut app,
        create,
        IntentReply::Session(wrong_master, Replayed::No),
    );
    assert!(recorder.take().is_empty());
    assert!(app.layers.wizard().unwrap().created.is_none());
    reply(
        &mut app,
        create,
        IntentReply::Session(row.clone(), Replayed::No),
    );
    let (policy, frozen) = only(&recorder);
    assert!(matches!(&frozen, Intent::MutateKeyed {
        mutation: Mutation::SetPolicy { session, add_rules, .. }, ..
    } if *session == row.id && add_rules.len() == 2));

    reply(&mut app, create, policy_queued(row.id.master()));
    assert_eq!(app.layers.wizard().unwrap().created, Some(row.id));
    assert!(recorder.take().is_empty());
    fail(&mut app, policy, IntentFailure::Abandoned);
    let submission = app.layers.wizard().unwrap().submission.as_ref().unwrap();
    assert_eq!(submission.phases()[0].1, PhaseState::Committed);
    go(&mut app, Nav::Primary);
    let (retry, intent) = only(&recorder);
    assert_eq!(intent, frozen);
    reply(&mut app, retry, policy_queued(row.id.master()));
    assert!(app.layers.wizard().is_none());
    assert_eq!(app.active, Some(row.id));
}

#[test]
fn retry_after_terminal_conflict_uses_a_fresh_key_for_the_edited_draft() {
    let (mut app, recorder) = demo();
    at_review(&mut app, Preset::Ask);
    go(&mut app, Nav::Primary);
    let (id, request) = only(&recorder);
    fail(
        &mut app,
        id,
        IntentFailure::Conflict(RpcFailure {
            code: RpcCode::PreconditionFailed,
            message: "project archived".into(),
            retry_after_ms: None,
            detail: RpcFailureDetail::Precondition(PreconditionView::ProjectArchived),
        }),
    );
    send(&mut app, WizardMsg::Title("corrected draft".into()));
    go(&mut app, Nav::Primary);
    let (_, retry) = only(&recorder);
    let Intent::MutateKeyed { key: original, .. } = request else {
        panic!("session creation must be keyed");
    };
    assert!(matches!(retry, Intent::MutateKeyed {
        key, mutation: Mutation::CreateSession { title, .. },
    } if key != original && title.as_deref() == Some("corrected draft")));
}

#[test]
fn project_child_returns_to_the_exact_session_and_enables_partial_cleanup() {
    let (mut app, recorder) = demo();
    let profile = ready(&mut app);
    send(&mut app, WizardMsg::Open(Kind::Session));
    let parent = app.layers.wizard_id().unwrap();
    send(&mut app, WizardMsg::AddProject);
    let child = app.layers.wizard_id().unwrap();
    assert_ne!(parent, child);
    send(&mut app, WizardMsg::Folder("/master/new-project".into()));
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    let mut project = app.model.list.projects[0].clone();
    project.id = Q::new(
        project.id.master(),
        client_state::re_exports::ProjectId::from_bytes([77; 16]),
    );
    reply(
        &mut app,
        id,
        IntentReply::Project(project.clone(), Replayed::No),
    );
    assert_eq!(app.layers.wizard_id(), Some(parent));
    assert_eq!(
        app.layers.wizard().unwrap().inputs().project,
        Some(project.id)
    );
    send(&mut app, WizardMsg::Profile(profile));
    send(&mut app, WizardMsg::Preset(Preset::Reads));
    to_review(&mut app);
    go(&mut app, Nav::Primary);
    let (create, intent) = only(&recorder);
    assert!(matches!(intent, Intent::MutateKeyed {
        mutation: Mutation::CreateSession { project: target, .. }, ..
    } if target == project.id));
    let mut row = renamed(&app.model.list.sessions[0], 92, "partial session");
    row.project = *project.id.id();
    reply(
        &mut app,
        create,
        IntentReply::Session(row.clone(), Replayed::No),
    );
    let (policy, _) = only(&recorder);
    fail(
        &mut app,
        policy,
        IntentFailure::Rejected(RpcFailure {
            code: RpcCode::InvalidRequest,
            message: "invalid policy".into(),
            retry_after_ms: None,
            detail: RpcFailureDetail::None,
        }),
    );
    go(&mut app, Nav::Cancel);
    assert!(app.layers.confirmation().is_some());
    send(&mut app, WizardMsg::Leave(Leave::Remove));
    let (remove, request) = only(&recorder);
    assert_eq!(
        request,
        Intent::Mutate(Mutation::DeleteSession { session: row.id })
    );
    reply(
        &mut app,
        remove,
        IntentReply::SessionDeleted(row.id, Replayed::No),
    );
    let (archive, request) = only(&recorder);
    assert_eq!(
        request,
        Intent::Mutate(Mutation::ArchiveProject {
            project: project.id
        })
    );
    project.archived = true;
    reply(
        &mut app,
        archive,
        IntentReply::Project(project, Replayed::No),
    );
    assert!(app.layers.wizard().is_none());
}

#[test]
fn closing_while_pending_ignores_the_late_acknowledgement() {
    let (mut app, recorder) = demo();
    at_review(&mut app, Preset::Ask);
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    go(&mut app, Nav::Esc);
    assert!(app.layers.confirmation().is_some());
    send(&mut app, WizardMsg::Leave(Leave::Keep));
    assert!(app.layers.wizard().is_none());
    let before = app.active;
    let row = renamed(&app.model.list.sessions[0], 99, "no longer mounted");
    reply(&mut app, id, IntentReply::Session(row, Replayed::No));
    assert_eq!(app.active, before);
    assert!(recorder.take().is_empty());
}

#[test]
fn a_started_session_closes_setup_for_good() {
    let (mut app, recorder) = demo();
    at_review(&mut app, Preset::Ask);
    go(&mut app, Nav::Primary);
    let (id, _) = only(&recorder);
    app.layers.set_setup(true);
    let row = renamed(&app.model.list.sessions[0], 91, "created");
    reply(&mut app, id, IntentReply::Session(row, Replayed::No));
    assert!(!app.onboarding_visible());
    assert!(app.onboarding.dismissed);
}
