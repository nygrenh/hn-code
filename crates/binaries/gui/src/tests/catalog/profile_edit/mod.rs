//! Editing a listed profile: only changed fields are sent against the listed
//! revision, and a stale edit keeps the changes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{
    BaseUrlChange, ClientEvent, Intent, IntentFailure, IntentReply, IntentStatus, Mutation,
    OpenRouterView, ProfileParams, ProfileView, ProviderView, Q, ReasoningChoice, Replayed,
    RpcCode, RpcFailure, RpcFailureDetail,
};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::profiles::{ParamsMsg, ProfilesMsg, ReasoningMode, RoutingMsg, Step};
use crate::wizard::{Nav, PhaseState, Submission};

use super::openrouter::{expected_params, expected_routing, only_mutation, params, pm, routing};
use super::profiles::{fail, key_kept, nav, only_intent, openai};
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
fn an_edit_starts_prefilled_without_the_provider_step() {
    let (app, _, profile) = editing();
    let form = app.layers.profiles().unwrap();
    assert!(form.wizard && form.from_list && !form.fresh);
    assert_eq!(form.steps.first(), Some(&Step::Connection));
    assert!(form.steps.contains(&Step::Reasoning) && form.steps.contains(&Step::Routing));
    assert_eq!(form.name, profile.name);
    assert_eq!(form.model, profile.model);
    assert_eq!(form.base_url, "https://proxy.example/api");
    assert_eq!(form.routing.order, "anthropic, amazon-bedrock");
    drop(app.view());
}

#[test]
fn an_unchanged_edit_sends_nothing_and_says_why() {
    let (mut app, recorder, _) = editing();
    let form = app.layers.profiles().unwrap();
    let mut probe = form.clone();
    probe.flow.show(probe.steps.len() - 1);
    assert_eq!(
        app.profile_blocked(&probe).as_deref(),
        Some("Change something first")
    );
    app.profile_submit();
    assert!(recorder.take().is_empty());
    let form = app.layers.profiles().unwrap();
    assert!(matches!(
        form.note,
        Some(crate::profiles::ProfileFeedback::NoChanges)
    ));
    assert!(matches!(form.flow.submission, Submission::Idle));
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
    app.profile_submit();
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
    assert!(app.layers.profiles().unwrap().flow.submission.is_busy());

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
    let form = app.layers.profiles().unwrap();
    assert_eq!(form.editing.as_ref().unwrap().original, saved);
    assert!(matches!(form.flow.submission, Submission::Done));
    drop(app.view());
}

#[test]
fn replacing_the_key_keeps_it_until_the_master_stored_it() {
    let (mut app, recorder, profile) = editing();
    pm(&mut app, ProfilesMsg::ReplaceKey(true));
    let blocked = app.profile_blocked(app.layers.profiles().unwrap());
    assert!(blocked.unwrap().contains("new key"));
    pm(
        &mut app,
        ProfilesMsg::Secret(SecretText::new(" sk-new ".into())),
    );
    // Only the key changed: one phase, no field update.
    app.profile_submit();
    let (id, intent) = only_intent(&recorder);
    assert_eq!(
        intent,
        Intent::Mutate(Mutation::SetProfileSecret {
            master: profile.id.master(),
            profile: *profile.id.id(),
            secret: client_state::view::SecretBytes::new(b"sk-new".to_vec()),
        })
    );
    fail(&mut app, id, "storage offline");
    assert!(key_kept(&app));
    nav(&mut app, Nav::Primary);
    let (id, _) = only_intent(&recorder);
    let stored = ProfileView {
        revision: 5,
        ..profile
    };
    reply(&mut app, id, IntentReply::Profile(stored, Replayed::No));
    let form = app.layers.profiles().unwrap();
    assert!(matches!(form.flow.submission, Submission::Done));
    assert!(form.secret.is_blank() && !form.replace_key);
}

#[test]
fn a_saved_edit_then_a_failed_key_retries_only_the_key() {
    let (mut app, recorder, profile) = editing();
    pm(&mut app, ProfilesMsg::Name("renamed".into()));
    pm(&mut app, ProfilesMsg::ReplaceKey(true));
    pm(
        &mut app,
        ProfilesMsg::Secret(SecretText::new("sk-new".into())),
    );
    app.profile_submit();
    let (id, edit) = only_mutation(&recorder);
    assert!(matches!(edit, Mutation::UpdateProfile { .. }));
    let saved = ProfileView {
        name: "renamed".into(),
        revision: 5,
        ..profile
    };
    reply(&mut app, id, IntentReply::Profile(saved, Replayed::No));
    let (id, intent) = only_intent(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::SetProfileSecret { .. })
    ));
    fail(&mut app, id, "storage offline");
    assert!(key_kept(&app));
    nav(&mut app, Nav::Primary);
    let (_, intent) = only_intent(&recorder);
    assert!(matches!(
        intent,
        Intent::Mutate(Mutation::SetProfileSecret { .. })
    ));
}

#[test]
fn a_stale_edit_is_reported_keeps_the_changes_and_can_retry() {
    let (mut app, recorder, _) = editing();
    params(&mut app, ParamsMsg::Mode(ReasoningMode::Off));
    app.profile_submit();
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
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
    let form = app.layers.profiles().unwrap();
    let PhaseState::Failed(cause) = &form.flow.submission.phases()[0].state else {
        panic!("a failed phase");
    };
    let text = cause.text();
    assert!(text.contains("conflicts with current state"), "{text}");
    assert!(!text.contains("revision mismatch"));
    assert_eq!(form.params.mode, ReasoningMode::Off);
    assert!(app.notices.is_empty());
    nav(&mut app, Nav::Primary);
    assert!(matches!(
        only_mutation(&recorder).1,
        Mutation::UpdateProfile { .. }
    ));
}

#[test]
fn cancelling_an_edit_returns_to_the_list() {
    let (mut app, _, _) = editing();
    nav(&mut app, Nav::Cancel);
    let form = app.layers.profiles().unwrap();
    assert!(!form.wizard && form.editing.is_none());
}
