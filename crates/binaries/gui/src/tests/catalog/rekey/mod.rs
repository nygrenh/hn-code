//! Replacing a stored profile's key from the list: kept until stored, never shown.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentReply, IntentStatus, MasterPhase, Mutation,
    NotFoundEntity, ProfileParams, ProfileView, ProviderView, Q, Replayed, RpcCode, RpcFailure,
    RpcFailureDetail, SecretBytes,
};

use crate::app::{App, ConfirmMsg, Message};
use crate::connection::SecretText;
use crate::form::{Failure, PhaseState};
use crate::profiles::ProfilesMsg;

use super::{Recorder, demo, reply};

const KEY: &str = "sk-replacement-key";

fn pm(app: &mut App, m: ProfilesMsg) {
    drop(app.update(Message::Profiles(m)));
}

fn type_key(app: &mut App, key: &str) {
    pm(app, ProfilesMsg::Secret(SecretText::new(key.into())));
}

fn profile(master: MasterId) -> ProfileView {
    ProfileView {
        id: Q::new(master, ProfileId::from_bytes([7; 16])),
        name: "fast".into(),
        provider: ProviderView::OpenAi,
        model: "gpt-test".into(),
        base_url: None,
        server: client_state::re_exports::ServerAddress::of_url("http://localhost:1")
            .expect("server"),
        params: ProfileParams::default(),
        has_secret: false,
        revision: 1,
    }
}

/// The demo with one listed profile, its key replacement started and typed.
fn typed() -> (App, Arc<Recorder>, MasterId, ProfileView) {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    let listed = profile(master);
    app.catalog.offers.entry(master).or_default().profiles = vec![listed.clone()];
    pm(&mut app, ProfilesMsg::Open);
    pm(&mut app, ProfilesMsg::RekeyStart(master, *listed.id.id()));
    type_key(&mut app, &format!(" {KEY} "));
    drop(app.view());
    (app, recorder, master, listed)
}

/// The typed key is not in the shell's `Debug`.
fn assert_key_hidden(app: &App) {
    assert!(!format!("{app:?}").contains(KEY));
}

fn key_kept(app: &App) -> bool {
    app.layers
        .profiles()
        .is_some_and(|r| r.key_only && !r.secret.is_blank())
}

fn note(app: &App) -> String {
    if let Some(form) = app.layers.profiles()
        && let Some(submission) = &form.submission
        && let Some((_, PhaseState::Failed(Failure::Retry(issue)))) = submission.current()
    {
        return issue.wording().headline.into_owned();
    }
    app.layers
        .profiles()
        .unwrap()
        .note
        .as_ref()
        .map(|note| note.wording().headline.into_owned())
        .unwrap_or_default()
}

#[test]
fn the_new_key_is_sent_once_and_kept_only_until_stored() {
    let (mut app, recorder, master, listed) = typed();
    assert!(!format!("{app:?}").contains(KEY));
    app.profile_submit();
    let mut sent = recorder.take();
    assert_eq!(sent.len(), 1);
    let (id, intent) = sent.remove(0);
    let Intent::MutateKeyed { mutation: set, .. } = intent else {
        panic!("a mutation");
    };
    assert_eq!(
        set,
        Mutation::SetProfileSecret {
            master,
            profile: *listed.id.id(),
            secret: SecretBytes::new(KEY.as_bytes().to_vec()),
        }
    );
    assert!(!format!("{set:?}").contains(KEY));
    assert_key_hidden(&app);
    // Submitting while it is sent does nothing.
    app.profile_submit();
    assert!(recorder.take().is_empty());

    let mut updated = listed;
    updated.has_secret = true;
    updated.revision = 2;
    reply(
        &mut app,
        id,
        IntentReply::Profile(updated.clone(), Replayed::No),
    );
    assert_eq!(app.catalog.offers[&master].profiles, vec![updated]);
    assert!(app.layers.profiles().is_none_or(|form| !form.key_only));
    assert_eq!(note(&app), "Replaced the key of fast");
    assert_key_hidden(&app);
}

#[test]
fn a_disconnected_master_gets_nothing_and_the_key_stays() {
    let (mut app, recorder, master, _) = typed();
    let mut model = (*app.model).clone();
    for row in model.masters.iter_mut().filter(|m| m.id == master) {
        row.phase = MasterPhase::Disconnected;
    }
    drop(app.update(Message::Snapshot(Arc::new(model))));
    recorder.take();
    app.profile_submit();
    assert!(recorder.take().is_empty());
    assert!(note(&app).starts_with("Connect to the master"));
    assert!(key_kept(&app));
}

#[test]
fn an_unlisted_profile_or_blank_key_is_refused_locally() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    let listed = profile(master);
    app.catalog.offers.entry(master).or_default().profiles = vec![listed.clone()];
    pm(&mut app, ProfilesMsg::Open);
    let unlisted = ProfileId::from_bytes([9; 16]);
    pm(&mut app, ProfilesMsg::RekeyStart(master, unlisted));
    assert!(note(&app).starts_with("That profile is no longer listed"));
    assert!(recorder.take().is_empty());

    pm(&mut app, ProfilesMsg::RekeyStart(master, *listed.id.id()));
    app.profile_submit();
    assert!(recorder.take().is_empty());
    assert_eq!(note(&app), "Type the new API key");
}

#[test]
fn an_unknown_profile_on_the_master_is_reported() {
    let (mut app, recorder, _, _) = typed();
    app.profile_submit();
    let (id, _) = recorder.take().remove(0);
    let failure = IntentFailure::Rejected(RpcFailure {
        code: RpcCode::NotFound,
        message: "profile not found".into(),
        retry_after_ms: None,
        detail: RpcFailureDetail::NotFound(NotFoundEntity::Profile),
    });
    let status = IntentStatus::Failed(failure);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
    assert!(!app.layers.profiles().unwrap().submitting_request());
    let text = note(&app);
    assert!(!text.is_empty(), "{text}");
    assert!(!text.contains("profile not found"), "{text}");
    assert!(app.feedback.is_empty());
    assert!(key_kept(&app));
    assert_key_hidden(&app);
    discard(&mut app);
    assert!(app.layers.profiles().is_none_or(|form| !form.key_only));
}

#[test]
fn an_old_key_reply_leaves_the_replacement_editor_untouched() {
    let (mut app, recorder, master, listed) = typed();
    app.profile_submit();
    let (id, _) = recorder.take().remove(0);
    super::profiles::fail(&mut app, id, "failure");
    discard(&mut app);
    pm(&mut app, ProfilesMsg::RekeyStart(master, *listed.id.id()));
    type_key(&mut app, "new draft");
    let replacement = app.layers.focus_key();
    let mut updated = listed;
    updated.has_secret = true;
    reply(&mut app, id, IntentReply::Profile(updated, Replayed::No));
    assert_eq!(app.layers.focus_key(), replacement);
    assert_eq!(app.layers.profiles().unwrap().secret.expose(), "new draft");
}

fn discard(app: &mut App) {
    let owner = app.layers.profile_owner().unwrap();
    drop(app.update(Message::FormCancel(owner)));
    let confirm = app.layers.focus_key().unwrap();
    assert_ne!(confirm, owner);
    drop(app.update(Message::Confirm(ConfirmMsg::Discard(confirm))));
}
