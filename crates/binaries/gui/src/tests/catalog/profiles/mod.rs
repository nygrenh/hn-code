//! The model profile screen adds a profile with its key and never keeps the key.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::ProfileId;
use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, Mutation,
    ProfileParams, ProfileView, ProviderKind, ProviderView, Q, Replayed, RpcCode, RpcFailure,
    RpcFailureDetail, SecretBytes,
};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::palette::Cmd;
use crate::profiles::{KindChoice, ProfilesMsg};

use super::{Recorder, demo, reply, two_masters};

const KEY: &str = "sk-very-secret-key";

fn pm(app: &mut App, m: ProfilesMsg) {
    drop(app.update(Message::Profiles(m)));
}

pub(super) fn openai() -> KindChoice {
    KindChoice(ProviderKind::OpenAi, "OpenAI-compatible".into())
}

fn fill(app: &mut App, model: &str, base_url: &str) {
    pm(app, ProfilesMsg::Name(" fast ".into()));
    pm(app, ProfilesMsg::Kind(openai()));
    pm(app, ProfilesMsg::Model(model.into()));
    pm(app, ProfilesMsg::BaseUrl(base_url.into()));
    pm(
        app,
        ProfilesMsg::Secret(SecretText::new(format!(" {KEY} "))),
    );
}

/// The key is gone from the form, its `Debug` and the shell's `Debug`.
fn assert_key_dropped(app: &App) {
    let form = app.profiles.as_ref().unwrap();
    assert!(form.secret.is_blank());
    assert!(!format!("{form:?} {app:?}").contains(KEY));
}

fn sent_add(recorder: &Recorder) -> (IntentId, Mutation) {
    let mut sent = recorder.take();
    assert_eq!(sent.len(), 1, "{sent:?}");
    match sent.remove(0) {
        (id, Intent::Mutate(add @ Mutation::AddProfile { .. })) => (id, add),
        other => panic!("an add, got {other:?}"),
    }
}

#[test]
fn a_profile_is_added_with_its_key_and_the_key_is_not_kept() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    drop(app.update(Cmd::Profiles.message()));
    assert!(app.profiles.is_some());
    fill(&mut app, "gpt-test", "");
    let typed = format!(
        "{:?}",
        Message::Profiles(ProfilesMsg::Secret(SecretText::new(KEY.into())))
    );
    assert!(!typed.contains(KEY));
    drop(app.view());
    pm(&mut app, ProfilesMsg::Submit);
    let (id, add) = sent_add(&recorder);
    assert_eq!(
        add,
        Mutation::AddProfile {
            master,
            name: "fast".into(),
            provider: ProviderView::OpenAi,
            model: "gpt-test".into(),
            base_url: None,
            params: ProfileParams::default(),
            secret: Some(SecretBytes::new(KEY.as_bytes().to_vec())),
        }
    );
    assert!(!format!("{add:?}").contains(KEY));
    assert_key_dropped(&app);
    // A second submit while adding sends nothing.
    pm(&mut app, ProfilesMsg::Submit);
    assert!(recorder.take().is_empty());

    let profile = ProfileView {
        id: Q::new(master, ProfileId::from_bytes([7; 16])),
        name: "fast".into(),
        provider: ProviderView::OpenAi,
        model: "gpt-test".into(),
        base_url: None,
        params: ProfileParams::default(),
        has_secret: true,
        revision: 1,
    };
    reply(
        &mut app,
        id,
        IntentReply::Profile(profile.clone(), Replayed::No),
    );
    assert!(app.catalog.offers[&master].profiles.contains(&profile));
    let form = app.profiles.as_ref().unwrap();
    assert_eq!(form.note.as_deref(), Some("Added fast"));
    assert!(form.name.is_empty() && !form.adding);
    assert_eq!(form.step, Some(crate::profiles::SetupStep::Provider));
    drop(app.view());
}

#[test]
fn invalid_input_is_refused_locally_and_the_key_is_dropped() {
    let (mut app, recorder) = demo();
    pm(&mut app, ProfilesMsg::Open);
    for (model, base_url) in [("", ""), ("gpt", "ftp://x"), ("gpt", "localhost")] {
        fill(&mut app, model, base_url);
        pm(&mut app, ProfilesMsg::Submit);
        assert!(recorder.take().is_empty(), "{model:?} {base_url:?}");
        assert!(app.profiles.as_ref().unwrap().note.is_some());
        assert_key_dropped(&app);
    }
    pm(&mut app, ProfilesMsg::Name("x".repeat(65)));
    pm(&mut app, ProfilesMsg::Model("gpt".into()));
    pm(&mut app, ProfilesMsg::BaseUrl(String::new()));
    pm(&mut app, ProfilesMsg::Submit);
    assert!(recorder.take().is_empty());
}

#[test]
fn several_masters_need_one_chosen() {
    let (model, _other) = two_masters();
    let (mut app, recorder) = super::app_with(model);
    pm(&mut app, ProfilesMsg::Open);
    fill(&mut app, "gpt", "");
    pm(&mut app, ProfilesMsg::Submit);
    assert!(recorder.take().is_empty());
    assert!(
        app.profiles
            .as_ref()
            .unwrap()
            .note
            .as_deref()
            .unwrap()
            .starts_with("Choose a master")
    );
}

#[test]
fn a_rejected_profile_is_reported_and_the_key_is_not_kept() {
    let (mut app, recorder) = demo();
    pm(&mut app, ProfilesMsg::Open);
    fill(&mut app, "gpt", "https://llm.example");
    pm(&mut app, ProfilesMsg::Submit);
    let (id, _) = sent_add(&recorder);
    let failure = IntentFailure::Rejected(RpcFailure {
        code: RpcCode::InvalidRequest,
        message: "unknown provider".into(),
        retry_after_ms: None,
        detail: RpcFailureDetail::None,
    });
    let status = IntentStatus::Failed(failure);
    drop(app.update(Message::Client(ClientEvent::Intent { id, status })));
    let form = app.profiles.as_ref().unwrap();
    assert!(!form.adding);
    assert!(
        form.note
            .as_deref()
            .unwrap()
            .starts_with("Profile not added")
    );
    assert_eq!(form.name, " fast ", "the other fields stay for a fix");
    assert_key_dropped(&app);
    pm(&mut app, ProfilesMsg::Close);
    assert!(app.profiles.is_none());
}
