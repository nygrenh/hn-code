//! Editing a listed profile: only changed fields are sent against the listed
//! revision, and a stale edit keeps the changes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{
    BaseUrlChange, ClientEvent, ContextWindow, Intent, IntentFailure, IntentReply, IntentStatus,
    Mutation, OpenRouterView, ProfileParams, ProfileView, ProviderView, Q, ReasoningChoice,
    Replayed, RpcCode, RpcFailure, RpcFailureDetail, WindowSource,
};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::form::{Failure, PhaseState};
use crate::profiles::{ParamsMsg, ProfilesMsg, ReasoningMode, RoutingMsg};
use crate::wizard::Nav;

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
        server: client_state::re_exports::ServerAddress::of_url("http://localhost:1")
            .expect("server"),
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
    let owner = app.layers.profile_owner().unwrap();
    pm(
        &mut app,
        ProfilesMsg::EditStart(owner, master, *profile.id.id()),
    );
    drop(app.view());
    recorder.take();
    (app, recorder, profile)
}

#[test]
fn an_edit_starts_prefilled_without_the_provider_step() {
    let (app, _, profile) = editing();
    let form = app.layers.profiles().unwrap();
    assert!(form.editing_form() && !form.wizard);
    assert!(form.steps.is_empty());
    assert!(!form.dirty());
    assert_eq!(form.name, profile.name);
    assert_eq!(form.model, profile.model);
    assert_eq!(form.base_url, "https://proxy.example/api");
    assert_eq!(form.routing.order, "anthropic, amazon-bedrock");
    drop(app.view());
}

#[test]
fn an_unchanged_edit_sends_nothing_and_says_why() {
    let (mut app, recorder, _) = editing();
    app.profile_submit();
    assert!(recorder.take().is_empty());
    let form = app.layers.profiles().unwrap();
    assert!(matches!(
        form.note,
        Some(crate::profiles::ProfileFeedback::NoChanges)
    ));
    assert!(form.submission.is_none());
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
    assert!(app.layers.profiles().unwrap().submitting_request());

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
    assert!(!form.editing_form());
    drop(app.view());
}

#[test]
fn replacing_the_key_keeps_it_until_the_master_stored_it() {
    let (mut app, recorder, profile) = editing();
    pm(&mut app, ProfilesMsg::ReplaceKey(true));
    app.profile_submit();
    assert!(recorder.take().is_empty());
    assert!(matches!(
        app.layers.profiles().unwrap().note,
        Some(crate::profiles::ProfileFeedback::Invalid(
            crate::profiles::ValidationIssue::ReplacementKeyRequired
        ))
    ));
    pm(
        &mut app,
        ProfilesMsg::Secret(SecretText::new(" sk-new ".into())),
    );
    // Only the key changed: one phase, no field update.
    app.profile_submit();
    let (id, intent) = only_intent(&recorder);
    let Intent::MutateKeyed { mutation, .. } = intent else {
        panic!("a keyed mutation")
    };
    assert_eq!(
        mutation,
        Mutation::SetProfileSecret {
            master: profile.id.master(),
            profile: *profile.id.id(),
            secret: client_state::view::SecretBytes::new(b"sk-new".to_vec()),
        }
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
    assert!(!form.editing_form());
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
    reply(
        &mut app,
        id,
        IntentReply::Profile(saved.clone(), Replayed::No),
    );
    let form = app.layers.profiles().unwrap();
    assert_eq!(form.editing.as_ref().unwrap().original, saved);
    assert_eq!(form.name, "renamed");
    assert_eq!(
        form.submission.as_ref().unwrap().phases()[0].1,
        PhaseState::Committed
    );
    let (key_id, pending) = only_intent(&recorder);
    assert!(matches!(
        pending,
        Intent::MutateKeyed {
            mutation: Mutation::SetProfileSecret { .. },
            ..
        }
    ));
    fail(&mut app, key_id, "storage offline");
    assert!(key_kept(&app));
    nav(&mut app, Nav::Primary);
    let (retry, intent) = only_intent(&recorder);
    assert_ne!(key_id, retry);
    assert_eq!(pending, intent);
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
    let PhaseState::Failed(Failure::Retry(cause)) =
        &form.submission.as_ref().unwrap().phases()[0].1
    else {
        panic!("a failed phase");
    };
    let text = crate::errors::wording_text(cause.wording());
    assert!(text.contains("conflicts with current state"), "{text}");
    assert!(!text.contains("revision mismatch"));
    assert_eq!(form.params.mode, ReasoningMode::Off);
    assert!(app.feedback.is_empty());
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

#[test]
fn a_failed_field_update_keeps_the_key_and_cannot_start_the_key_phase() {
    let (mut app, recorder, profile) = editing();
    pm(&mut app, ProfilesMsg::Name("renamed".into()));
    pm(&mut app, ProfilesMsg::ReplaceKey(true));
    pm(
        &mut app,
        ProfilesMsg::Secret(SecretText::new("sk-pending".into())),
    );
    app.profile_submit();
    let (id, original) = only_intent(&recorder);
    fail(&mut app, id, "fields rejected");
    assert!(recorder.take().is_empty());
    assert!(key_kept(&app));
    assert_eq!(
        app.layers
            .profiles()
            .unwrap()
            .editing
            .as_ref()
            .unwrap()
            .original,
        profile
    );
    nav(&mut app, Nav::Primary);
    let (retry, intent) = only_intent(&recorder);
    assert_ne!(id, retry);
    assert_eq!(original, intent);
}

#[test]
fn a_wrong_profile_or_duplicate_field_reply_cannot_advance_key_replacement() {
    let (mut app, recorder, profile) = editing();
    pm(&mut app, ProfilesMsg::Name("renamed".into()));
    pm(&mut app, ProfilesMsg::ReplaceKey(true));
    pm(
        &mut app,
        ProfilesMsg::Secret(SecretText::new("sk-pending".into())),
    );
    app.profile_submit();
    let (id, _) = only_intent(&recorder);
    let saved = ProfileView {
        name: "renamed".into(),
        revision: 5,
        ..profile
    };
    let wrong = ProfileView {
        id: Q::new(saved.id.master(), ProfileId::from_bytes([9; 16])),
        ..saved.clone()
    };
    reply(&mut app, id, IntentReply::Profile(wrong, Replayed::No));
    assert!(recorder.take().is_empty());
    let wrong_master = ProfileView {
        id: Q::new(MasterId::from_bytes([11; 32]), *saved.id.id()),
        ..saved.clone()
    };
    reply(
        &mut app,
        id,
        IntentReply::Profile(wrong_master, Replayed::No),
    );
    assert!(recorder.take().is_empty());
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status: IntentStatus::Completed(IntentReply::Profile(saved.clone(), Replayed::No)),
        action: Some(std::sync::Arc::new(client_state::view::IntentAction {
            target: client_state::view::Target::Profile(saved.id),
            kind: client_state::view::MutationKind::SetProfileSecret,
        })),
    })));
    assert!(recorder.take().is_empty());
    reply(
        &mut app,
        id,
        IntentReply::Profile(saved.clone(), Replayed::No),
    );
    let (key_id, _) = only_intent(&recorder);
    reply(&mut app, id, IntentReply::Profile(saved, Replayed::No));
    assert!(recorder.take().is_empty());
    fail(&mut app, key_id, "key rejected");
    assert!(key_kept(&app));
}

#[test]
fn edits_preserve_unrecognized_params_and_routing_when_other_fields_change() {
    use client_state::view::{DataCollection, Quantization, ReasoningVisibility};

    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    let mut profile = listed(master);
    profile.params.reasoning = ReasoningChoice::Unknown(250);
    profile.params.reasoning_visibility = ReasoningVisibility::Unknown(251);
    let mut original_routing = expected_routing();
    original_routing
        .quantizations
        .push(Quantization::Unknown(252));
    original_routing.data_collection = Some(DataCollection::Unknown(253));
    profile.provider = ProviderView::OpenRouter(Box::new(original_routing.clone()));
    app.catalog.offers.entry(master).or_default().profiles = vec![profile.clone()];

    pm(&mut app, ProfilesMsg::Open);
    let owner = app.layers.profile_owner().unwrap();
    pm(
        &mut app,
        ProfilesMsg::EditStart(owner, master, *profile.id.id()),
    );
    params(&mut app, ParamsMsg::ContextWindow("300000".into()));
    routing(&mut app, RoutingMsg::MaxLatency("3000".into()));
    app.profile_submit();

    let (_, edit) = only_mutation(&recorder);
    let Mutation::UpdateProfile {
        params: Some(changed),
        openrouter: Some(routing),
        ..
    } = edit
    else {
        panic!("an update of parameters and routing");
    };
    assert_eq!(
        changed,
        ProfileParams {
            context_window: Some(ContextWindow {
                tokens: 300_000,
                source: WindowSource::User
            }),
            ..profile.params
        }
    );
    assert_eq!(
        *routing,
        OpenRouterView {
            max_latency_ms: Some(3000),
            ..original_routing
        }
    );
}

#[test]
fn a_control_from_a_replaced_layer_cannot_edit_or_save_the_current_form() {
    let (mut app, recorder, profile) = editing();
    let old = app.layers.profile_owner().unwrap();
    nav(&mut app, Nav::Cancel);
    let list = app.layers.profile_owner().unwrap();
    pm(
        &mut app,
        ProfilesMsg::EditStart(list, profile.id.master(), *profile.id.id()),
    );
    let current = app.layers.profile_owner().unwrap();
    assert_ne!(old, current);
    pm(
        &mut app,
        ProfilesMsg::InForm(old, Box::new(ProfilesMsg::Name("wrong".to_owned()))),
    );
    pm(&mut app, ProfilesMsg::Save(old));
    assert_eq!(app.layers.profiles().unwrap().name, profile.name);
    assert!(app.layers.profiles().unwrap().submission.is_none());
    assert!(recorder.take().is_empty());
}

fn editing_with(source: WindowSource) -> (App, std::sync::Arc<Recorder>, ProfileView) {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    let mut profile = listed(master);
    profile.params.context_window = Some(ContextWindow {
        tokens: 8_192,
        source,
    });
    app.catalog.offers.entry(master).or_default().profiles = vec![profile.clone()];
    pm(&mut app, ProfilesMsg::Open);
    let owner = app.layers.profile_owner().unwrap();
    let start = ProfilesMsg::EditStart(owner, master, *profile.id.id());
    pm(&mut app, start);
    recorder.take();
    (app, recorder, profile)
}

/// The parameters the save sends, if they differ.
fn params_sent(app: &mut App, recorder: &Recorder) -> Option<ProfileParams> {
    app.profile_submit();
    match only_mutation(recorder).1 {
        Mutation::UpdateProfile { params, .. } => params,
        other => panic!("an update, got {other:?}"),
    }
}

#[test]
fn a_new_model_or_address_drops_only_a_reported_window() {
    let moves = [
        ProfilesMsg::Model("anthropic/claude-y".into()),
        ProfilesMsg::BaseUrl("https://other.example/api".into()),
    ];
    for change in moves {
        for source in [WindowSource::Catalogue, WindowSource::Server] {
            let (mut app, recorder, _) = editing_with(source);
            pm(&mut app, change.clone());
            let params = params_sent(&mut app, &recorder).expect("the window is cleared");
            assert_eq!(params.context_window, None);
        }
        let (mut app, recorder, _) = editing_with(WindowSource::User);
        pm(&mut app, change);
        assert_eq!(params_sent(&mut app, &recorder), None);
    }
}

#[test]
fn a_window_typed_with_a_new_model_is_sent() {
    for source in [WindowSource::Catalogue, WindowSource::User] {
        let (mut app, recorder, _) = editing_with(source);
        pm(&mut app, ProfilesMsg::Model("anthropic/claude-y".into()));
        params(&mut app, ParamsMsg::ContextWindow("4096".into()));
        let sent = params_sent(&mut app, &recorder).expect("a new window");
        assert_eq!(
            sent.context_window,
            Some(ContextWindow {
                tokens: 4_096,
                source: WindowSource::User,
            })
        );
    }
}

#[test]
fn an_unrelated_edit_or_a_model_typed_back_keeps_the_window() {
    let (mut app, recorder, profile) = editing_with(WindowSource::Catalogue);
    pm(&mut app, ProfilesMsg::Model("anthropic/claude-".into()));
    assert!(
        app.layers
            .profiles()
            .unwrap()
            .params
            .context_window
            .is_empty()
    );
    pm(&mut app, ProfilesMsg::Model(profile.model.clone()));
    assert!(!app.layers.profiles().unwrap().dirty());
    params(&mut app, ParamsMsg::MaxOutput("512".into()));
    let sent = params_sent(&mut app, &recorder).expect("a new answer limit");
    assert_eq!(sent.context_window, profile.params.context_window);
}
