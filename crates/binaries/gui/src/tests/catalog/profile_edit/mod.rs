//! Editing a listed profile: only changed fields are sent against the listed
//! revision, and a stale edit keeps the changes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{
    BaseUrlChange, ClientEvent, IntentFailure, IntentReply, IntentStatus, Mutation, OpenRouterView,
    ProfileParams, ProfileView, ProviderView, Q, ReasoningChoice, Replayed, RpcCode, RpcFailure,
    RpcFailureDetail,
};

use crate::app::{App, Message};
use crate::profiles::{ParamsMsg, ProfilesMsg, ReasoningMode, RoutingMsg};

use super::openrouter::{expected_params, expected_routing, only_mutation, params, pm, routing};
use super::profiles::openai;
use super::{Recorder, demo, reply};

/// A listed OpenRouter profile on the demo master.
fn listed(master: MasterId) -> ProfileView {
    ProfileView {
        id: Q::new(master, ProfileId::from_bytes([3; 16])),
        name: "routed".into(),
        provider: ProviderView::OpenRouter(Box::new(expected_routing())),
        model: "anthropic/claude-x".into(),
        base_url: Some("https://proxy.example/api".into()),
        params: expected_params(),
        has_secret: true,
        revision: 4,
    }
}

fn editing() -> (App, std::sync::Arc<Recorder>, ProfileView) {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    let profile = listed(master);
    app.catalog.offers.entry(master).or_default().profiles = vec![profile.clone()];
    pm(&mut app, ProfilesMsg::Open);
    pm(&mut app, ProfilesMsg::EditStart(master, *profile.id.id()));
    drop(app.view());
    recorder.take();
    (app, recorder, profile)
}

#[test]
fn an_unchanged_edit_sends_nothing() {
    let (mut app, recorder, _) = editing();
    pm(&mut app, ProfilesMsg::Submit);
    assert!(recorder.take().is_empty());
    let form = app.profiles.as_ref().unwrap();
    assert_eq!(form.note.as_deref(), Some("Nothing changed"));
    assert!(!form.adding);
}

#[test]
fn enter_saves_an_edit_and_keeps_the_full_editor_after_success() {
    let (mut app, recorder, profile) = editing();
    assert!(app.profiles.as_ref().unwrap().step.is_none());
    pm(&mut app, ProfilesMsg::Name("renamed".into()));
    // Text fields send Next on Enter; existing-profile edits submit directly.
    pm(&mut app, ProfilesMsg::Next);
    let (id, edit) = only_mutation(&recorder);
    assert!(matches!(edit, Mutation::UpdateProfile { name: Some(name), .. } if name == "renamed"));
    let saved = ProfileView {
        name: "renamed".into(),
        revision: 5,
        ..profile
    };
    reply(&mut app, id, IntentReply::Profile(saved, Replayed::No));
    assert!(app.profiles.as_ref().unwrap().step.is_none());
    params(&mut app, ParamsMsg::Mode(ReasoningMode::Off));
    pm(&mut app, ProfilesMsg::Next);
    let (_, edit) = only_mutation(&recorder);
    assert!(matches!(
        edit,
        Mutation::UpdateProfile {
            expected_revision: 5,
            params: Some(ProfileParams {
                reasoning: ReasoningChoice::Off,
                ..
            }),
            ..
        }
    ));
}

#[test]
fn an_edit_sends_only_changed_fields_against_the_listed_revision() {
    let (mut app, recorder, profile) = editing();
    let master = profile.id.master();
    // The kind is fixed while editing.
    pm(&mut app, ProfilesMsg::Kind(openai()));
    pm(&mut app, ProfilesMsg::Model("anthropic/claude-y".into()));
    pm(&mut app, ProfilesMsg::BaseUrl(String::new()));
    routing(&mut app, RoutingMsg::Zdr(false));
    pm(&mut app, ProfilesMsg::Submit);
    let (id, edit) = only_mutation(&recorder);
    let routing = OpenRouterView {
        zdr: None,
        ..expected_routing()
    };
    assert_eq!(
        edit,
        Mutation::UpdateProfile {
            master,
            profile: *profile.id.id(),
            expected_revision: 4,
            name: None,
            model: Some("anthropic/claude-y".into()),
            base_url: BaseUrlChange::Clear,
            params: None,
            openrouter: Some(Box::new(routing.clone())),
        }
    );
    assert!(app.profiles.as_ref().unwrap().adding);

    let saved = ProfileView {
        model: "anthropic/claude-y".into(),
        base_url: None,
        provider: ProviderView::OpenRouter(Box::new(routing)),
        revision: 5,
        ..profile
    };
    reply(
        &mut app,
        id,
        IntentReply::Profile(saved.clone(), Replayed::No),
    );
    assert_eq!(app.catalog.offers[&master].profiles, vec![saved.clone()]);
    let form = app.profiles.as_ref().unwrap();
    assert_eq!(form.note.as_deref(), Some("Saved routed"));
    assert_eq!(form.editing.as_ref().unwrap().original, saved);
    assert!(!form.adding);
}

#[test]
fn a_stale_edit_is_reported_and_keeps_the_changes() {
    let (mut app, recorder, _) = editing();
    params(&mut app, ParamsMsg::Mode(ReasoningMode::Off));
    pm(&mut app, ProfilesMsg::Submit);
    let (id, edit) = only_mutation(&recorder);
    assert!(matches!(
        edit,
        Mutation::UpdateProfile {
            params: Some(ProfileParams {
                reasoning: ReasoningChoice::Off,
                ..
            }),
            openrouter: None,
            ..
        }
    ));
    let failure = IntentFailure::Conflict(RpcFailure {
        code: RpcCode::PreconditionFailed,
        message: "revision mismatch".into(),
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
            .starts_with("Changed elsewhere")
    );
    assert_eq!(form.params.mode, ReasoningMode::Off);
    assert!(app.notice.is_none());
    pm(&mut app, ProfilesMsg::EditCancel);
    let form = app.profiles.as_ref().unwrap();
    assert!(form.editing.is_none() && form.name.is_empty());
}
