//! The profile wizard creates a profile, then stores its key; a typed key is
//! never lost to a local or server failure.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::ProfileId;
use client_state::view::{
    ClientEvent, ContextWindow, Intent, IntentFailure, IntentId, IntentReply, IntentStatus,
    LocalModelListStatus, LocalModelView, LocalModelsView, Mutation, ProbedLocalModelsView,
    ProfileParams, ProfileView, ProviderKind, ProviderView, Q, ReadRequest, Replayed, RpcCode,
    RpcFailure, RpcFailureDetail, SecretBytes, WindowSource,
};

use crate::app::{App, Message};
use crate::connection::SecretText;
use crate::form::{Failure, PhaseState};
use crate::profiles::SubmitIssue;
use crate::profiles::{KindChoice, LocalModelCheck, ProfilesMsg};
use crate::wizard::Nav;

use super::{Recorder, demo, reply, two_masters};

pub(super) const KEY: &str = "sk-very-secret-key";

pub(super) fn pm(app: &mut App, m: ProfilesMsg) {
    drop(app.update(Message::Profiles(m)));
}

pub(super) fn add(app: &mut App) {
    if app.layers.profiles().is_none() {
        pm(app, ProfilesMsg::Open);
    }
    if app.layers.profiles().is_some_and(|form| !form.wizard) {
        let owner = app.layers.profile_owner().unwrap();
        pm(app, ProfilesMsg::Add(owner));
    }
}

pub(super) fn nav(app: &mut App, nav: Nav) {
    pm(app, ProfilesMsg::Nav(nav));
}

pub(super) fn openai() -> KindChoice {
    KindChoice(ProviderKind::OpenAi, "OpenAI-compatible".into())
}

/// Opens the wizard and fills an OpenAI-compatible draft.
pub(super) fn fill(app: &mut App, model: &str, base_url: &str) {
    add(app);
    pm(app, ProfilesMsg::Name(" fast ".into()));
    pm(app, ProfilesMsg::Kind(openai()));
    pm(app, ProfilesMsg::Model(model.into()));
    pm(app, ProfilesMsg::BaseUrl(base_url.into()));
    pm(
        app,
        ProfilesMsg::Secret(SecretText::new(format!(" {KEY} "))),
    );
}

pub(super) fn key_kept(app: &App) -> bool {
    !app.layers.profiles().unwrap().secret.is_blank()
}

fn assert_key_dropped(app: &App) {
    let form = app.layers.profiles().unwrap();
    assert!(form.secret.is_blank());
    assert!(!format!("{form:?} {app:?}").contains(KEY));
}

pub(super) fn only_intent(recorder: &Recorder) -> (IntentId, Intent) {
    let mut sent = recorder.take();
    assert_eq!(sent.len(), 1, "{sent:?}");
    sent.remove(0)
}

fn sent_add(recorder: &Recorder) -> (IntentId, Mutation) {
    match only_intent(recorder) {
        (
            id,
            Intent::MutateKeyed {
                mutation: add @ Mutation::AddProfile { .. },
                ..
            },
        ) => (id, add),
        other => panic!("an add, got {other:?}"),
    }
}

pub(super) fn profile(master: client_state::re_exports::MasterId) -> ProfileView {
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

pub(super) fn fail(app: &mut App, id: IntentId, message: &str) {
    let failure = IntentFailure::Rejected(RpcFailure {
        code: RpcCode::InvalidRequest,
        message: message.into(),
        retry_after_ms: None,
        detail: RpcFailureDetail::None,
    });
    let status = IntentStatus::Failed(failure);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
}

fn phase_states(app: &App) -> Vec<PhaseState<SubmitIssue>> {
    let form = app.layers.profiles().unwrap();
    form.submission
        .as_ref()
        .unwrap()
        .phases()
        .iter()
        .map(|(_, state)| state.clone())
        .collect()
}

#[test]
fn a_profile_is_created_then_its_key_is_stored_and_dropped() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    fill(&mut app, "gpt-test", "");
    drop(app.view());
    app.profile_submit();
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
            secret: None,
        }
    );
    assert!(key_kept(&app), "the key waits until the master stored it");
    assert!(!format!("{add:?}").contains(KEY));
    // A second submit while one runs sends nothing.
    app.profile_submit();
    assert!(recorder.take().is_empty());
    let created = profile(master);
    reply(
        &mut app,
        id,
        IntentReply::Profile(created.clone(), Replayed::No),
    );
    assert!(app.catalog.offers[&master].profiles.contains(&created));
    let (id, set) = only_intent(&recorder);
    assert_eq!(
        key_mutation(set),
        Mutation::SetProfileSecret {
            master,
            profile: *created.id.id(),
            secret: SecretBytes::new(KEY.as_bytes().to_vec()),
        }
    );
    let stored = ProfileView {
        has_secret: true,
        revision: 2,
        ..created
    };
    reply(&mut app, id, IntentReply::Profile(stored, Replayed::No));
    assert!(!app.layers.profiles().unwrap().wizard);
    assert_key_dropped(&app);
    drop(app.view());
}

#[test]
fn a_local_model_takes_the_size_its_server_reports() {
    let (mut app, recorder) = demo();
    add(&mut app);
    pm(&mut app, ProfilesMsg::LocalServer);
    pm(&mut app, ProfilesMsg::ProbeLocalModels);
    let (probe_id, _) = only_intent(&recorder);
    let model = LocalModelView {
        id: "local-model".into(),
        context_window_tokens: Some(32768),
    };
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: probe_id,
        status: IntentStatus::Completed(IntentReply::ProbedLocalModels(Box::new(
            ProbedLocalModelsView {
                status: LocalModelListStatus::Listed,
                models: vec![model.clone()],
            },
        ))),
        action: None,
    })));
    pm(&mut app, ProfilesMsg::LocalModel(model));
    let sent = |app: &App| app.layers.profiles().unwrap().params.limits().unwrap().0;
    let window = |tokens, source| Some(ContextWindow { tokens, source });
    assert_eq!(sent(&app), window(32768, WindowSource::Server));

    let typed =
        |text: &str| ProfilesMsg::Params(crate::profiles::ParamsMsg::ContextWindow(text.into()));
    pm(&mut app, typed("16384"));
    assert_eq!(sent(&app), window(16384, WindowSource::User));
    pm(&mut app, ProfilesMsg::UseReportedContext(false));
    assert_eq!(sent(&app), window(16384, WindowSource::User));
    pm(&mut app, ProfilesMsg::UseReportedContext(true));
    assert_eq!(sent(&app), window(32768, WindowSource::Server));
    pm(&mut app, ProfilesMsg::UseReportedContext(false));
    assert_eq!(sent(&app), None);
}

#[test]
fn local_profile_is_checked_after_the_profile_and_key_are_saved() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    add(&mut app);
    pm(&mut app, ProfilesMsg::LocalServer);
    pm(&mut app, ProfilesMsg::Name("fast".into()));
    pm(&mut app, ProfilesMsg::Model("local-model".into()));
    pm(&mut app, ProfilesMsg::Secret(SecretText::new(KEY.into())));
    pm(&mut app, ProfilesMsg::ProbeLocalModels);
    let (probe_id, probe) = only_intent(&recorder);
    assert!(matches!(probe, Intent::ProbeLocalModels { .. }));
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: probe_id,
        status: IntentStatus::Completed(IntentReply::ProbedLocalModels(Box::new(
            ProbedLocalModelsView {
                status: LocalModelListStatus::Listed,
                models: vec![LocalModelView {
                    id: "local-model".into(),
                    context_window_tokens: None,
                }],
            },
        ))),
        action: None,
    })));
    pm(
        &mut app,
        ProfilesMsg::LocalModel(LocalModelView {
            id: "local-model".into(),
            context_window_tokens: None,
        }),
    );
    app.profile_submit();
    let (id, _) = sent_add(&recorder);
    let created = ProfileView {
        model: "local-model".into(),
        base_url: Some(client_state::view::NINFER_LOCAL_BASE_URL.into()),
        ..profile(master)
    };
    reply(
        &mut app,
        id,
        IntentReply::Profile(created.clone(), Replayed::No),
    );
    let (id, _) = only_intent(&recorder);
    let stored = ProfileView {
        has_secret: true,
        revision: 2,
        ..created
    };
    reply(
        &mut app,
        id,
        IntentReply::Profile(stored.clone(), Replayed::No),
    );
    assert!(app.layers.profiles().unwrap().local_saved_profile.is_some());
    assert!(
        app.layers.profiles().unwrap().local_model_check.is_some(),
        "{:#?}",
        app.layers.profiles()
    );
    let (check_id, intent) = recorder
        .take()
        .into_iter()
        .find(|(_, intent)| matches!(intent, Intent::Read(ReadRequest::ListLocalModels(..))))
        .expect("a saved-profile local model check");
    assert_eq!(
        intent,
        Intent::Read(ReadRequest::ListLocalModels(master, *stored.id.id()))
    );
    assert!(app.layers.profiles().unwrap().wizard);
    assert_eq!(
        app.layers.profiles().unwrap().local_saved_profile,
        Some(stored.clone())
    );
    nav(&mut app, Nav::Primary);
    assert!(app.layers.profiles().unwrap().local_saved_profile.is_some());
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: check_id,
        status: IntentStatus::Completed(IntentReply::LocalModels(Box::new(LocalModelsView {
            profile_id: *stored.id.id(),
            profile_revision: stored.revision,
            configured_model: stored.model.clone(),
            status: LocalModelListStatus::Listed,
            models: vec![LocalModelView {
                id: "replacement-model".into(),
                context_window_tokens: Some(32768),
            }],
        }))),
        action: None,
    })));
    assert!(
        app.layers
            .profiles()
            .unwrap()
            .local_model_check
            .as_ref()
            .unwrap()
            .result
            .is_some()
    );
    nav(&mut app, Nav::Primary);
    assert!(app.layers.profiles().unwrap().local_saved_profile.is_some());
    pm(
        &mut app,
        ProfilesMsg::UseSavedSuggestion("replacement-model".into()),
    );
    let (update_id, update) = only_intent(&recorder);
    let Intent::MutateKeyed {
        mutation:
            Mutation::UpdateProfile {
                params: Some(params),
                ..
            },
        ..
    } = update
    else {
        panic!("an update with the size the server reports");
    };
    assert_eq!(
        params.context_window,
        Some(ContextWindow {
            tokens: 32768,
            source: WindowSource::Server,
        })
    );
    let revised = ProfileView {
        model: "replacement-model".into(),
        params,
        revision: 3,
        ..stored.clone()
    };
    reply(
        &mut app,
        update_id,
        IntentReply::Profile(revised.clone(), Replayed::No),
    );
    let (check_id, _) = recorder
        .take()
        .into_iter()
        .find(|(_, intent)| matches!(intent, Intent::Read(ReadRequest::ListLocalModels(..))))
        .expect("a check after replacing the suggested model");
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: check_id,
        status: IntentStatus::Completed(IntentReply::LocalModels(Box::new(LocalModelsView {
            profile_id: *revised.id.id(),
            profile_revision: revised.revision,
            configured_model: revised.model.clone(),
            status: LocalModelListStatus::Listed,
            models: vec![LocalModelView {
                id: revised.model.clone(),
                context_window_tokens: Some(32768),
            }],
        }))),
        action: None,
    })));
    let refreshed = ProfileView {
        revision: revised.revision + 1,
        ..revised
    };
    let offers = app.catalog.offers.get_mut(&master).unwrap();
    *offers
        .profiles
        .iter_mut()
        .find(|row| row.id == refreshed.id)
        .unwrap() = refreshed.clone();
    nav(&mut app, Nav::Primary);
    assert!(app.layers.profiles().unwrap().local_saved_profile.is_some());
    let owner = app.layers.profile_owner().unwrap();
    pm(
        &mut app,
        ProfilesMsg::CheckModels(owner, master, *refreshed.id.id()),
    );
    let (check_id, _) = only_intent(&recorder);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: check_id,
        status: IntentStatus::Completed(IntentReply::LocalModels(Box::new(LocalModelsView {
            profile_id: *refreshed.id.id(),
            profile_revision: refreshed.revision,
            configured_model: refreshed.model.clone(),
            status: LocalModelListStatus::Listed,
            models: vec![LocalModelView {
                id: refreshed.model.clone(),
                context_window_tokens: Some(32768),
            }],
        }))),
        action: None,
    })));
    nav(&mut app, Nav::Primary);
    assert!(!app.layers.profiles().unwrap().wizard);
    assert!(app.layers.wizard().is_none(), "no session form follows");
}

#[test]
fn saved_local_auth_failure_opens_key_replacement_and_keeps_profile_fields() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    add(&mut app);
    let saved = ProfileView {
        name: "local profile".into(),
        model: "local-model".into(),
        base_url: Some(client_state::view::NINFER_LOCAL_BASE_URL.into()),
        params: ProfileParams {
            max_output_tokens: Some(777),
            ..ProfileParams::default()
        },
        has_secret: true,
        ..profile(master)
    };
    app.catalog
        .offers
        .entry(master)
        .or_default()
        .profiles
        .push(saved.clone());
    {
        let form = app.layers.profiles_mut().unwrap();
        form.local_server = true;
        form.local_saved_profile = Some(saved.clone());
        form.local_model_check = Some(LocalModelCheck {
            profile: saved.id,
            profile_revision: saved.revision,
            asked: None,
            result: Some(LocalModelsView {
                profile_id: *saved.id.id(),
                profile_revision: saved.revision,
                configured_model: saved.model.clone(),
                status: LocalModelListStatus::AuthenticationFailed,
                models: vec![],
            }),
            failed: false,
        });
    }
    nav(&mut app, Nav::Primary);
    assert!(app.layers.profiles().unwrap().local_saved_profile.is_some());
    pm(&mut app, ProfilesMsg::ReplaceSavedKey);
    let form = app.layers.profiles().unwrap();
    assert!(form.key_only);
    assert!(form.editing.is_some());
    assert_eq!(form.name, saved.name);
    assert_eq!(form.model, saved.model);
    assert_eq!(form.base_url, client_state::view::NINFER_LOCAL_BASE_URL);
    assert_eq!(form.params.max_output, "777");
    assert!(form.secret.is_blank());
    pm(
        &mut app,
        ProfilesMsg::Secret(SecretText::new("replacement-key".into())),
    );
    nav(&mut app, Nav::Primary);
    let (id, intent) = only_intent(&recorder);
    assert!(matches!(
        intent,
        Intent::MutateKeyed {
            mutation: Mutation::SetProfileSecret { .. },
            ..
        }
    ));
    let replaced = ProfileView {
        has_secret: true,
        revision: saved.revision + 1,
        ..saved.clone()
    };
    reply(&mut app, id, IntentReply::Profile(replaced, Replayed::No));
    assert!(app.layers.profiles().unwrap().local_saved_profile.is_some());
}

#[test]
fn a_rejected_create_keeps_the_key_and_retry_sends_it_again() {
    let (mut app, recorder) = demo();
    fill(&mut app, "gpt", "https://llm.example");
    app.profile_submit();
    let (id, _) = sent_add(&recorder);
    fail(&mut app, id, "unknown provider");
    assert!(key_kept(&app));
    let states = phase_states(&app);
    let PhaseState::Failed(Failure::Retry(cause)) = &states[0] else {
        panic!("a failed phase, got {states:?}");
    };
    let text = crate::errors::wording_text(cause.wording());
    assert!(!text.contains("unknown provider"), "{text}");
    assert_eq!(app.layers.profiles().unwrap().name, " fast ");
    drop(app.view());
    nav(&mut app, Nav::Primary);
    let (_, add) = sent_add(&recorder);
    assert!(matches!(add, Mutation::AddProfile { .. }));
    assert!(key_kept(&app));
}

#[test]
fn a_failed_key_store_retries_only_the_key_and_never_creates_twice() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    fill(&mut app, "gpt-test", "");
    app.profile_submit();
    let (id, _) = sent_add(&recorder);
    let created = profile(master);
    reply(&mut app, id, IntentReply::Profile(created, Replayed::No));
    let (id, _) = only_intent(&recorder);
    fail(&mut app, id, "storage offline");
    assert!(key_kept(&app));
    assert_eq!(
        phase_states(&app)[0],
        PhaseState::Committed,
        "the profile exists"
    );
    // Retrying sends the key only.
    nav(&mut app, Nav::Primary);
    let (id, intent) = only_intent(&recorder);
    assert!(matches!(
        intent,
        Intent::MutateKeyed {
            mutation: Mutation::SetProfileSecret { .. },
            ..
        }
    ));
    fail(&mut app, id, "storage offline");
    // Going back and submitting again must not add a second profile.
    nav(&mut app, Nav::Back);
    assert!(key_kept(&app));
    app.profile_submit();
    let (_, intent) = only_intent(&recorder);
    assert!(matches!(
        intent,
        Intent::MutateKeyed {
            mutation: Mutation::SetProfileSecret { .. },
            ..
        }
    ));
}

#[test]
fn invalid_input_is_refused_locally_and_the_key_stays() {
    let (mut app, recorder) = demo();
    for (model, base_url) in [("", ""), ("gpt", "ftp://x"), ("gpt", "localhost")] {
        fill(&mut app, model, base_url);
        app.profile_submit();
        assert!(recorder.take().is_empty(), "{model:?} {base_url:?}");
        assert!(app.layers.profiles().unwrap().note.is_some());
        assert!(key_kept(&app));
    }
    pm(&mut app, ProfilesMsg::Name("x".repeat(65)));
    pm(&mut app, ProfilesMsg::Model("gpt".into()));
    pm(&mut app, ProfilesMsg::BaseUrl(String::new()));
    app.profile_submit();
    assert!(recorder.take().is_empty());
    assert!(key_kept(&app));
}

#[test]
fn several_masters_need_one_chosen() {
    let (model, _other) = two_masters();
    let (mut app, recorder) = super::app_with(model);
    fill(&mut app, "gpt", "");
    app.profile_submit();
    assert!(recorder.take().is_empty());
    let note = app
        .layers
        .profiles()
        .unwrap()
        .note
        .as_ref()
        .map(|note| crate::errors::wording_text(note.wording()))
        .unwrap();
    assert!(note.starts_with("Choose which master"), "{note}");
    let form = app.layers.profiles().unwrap();
    let why = app.profile_blocked(form).unwrap();
    assert!(why.contains("master"), "{why}");
}

fn key_mutation(intent: Intent) -> Mutation {
    let Intent::MutateKeyed { mutation, .. } = intent else {
        panic!("a keyed mutation");
    };
    mutation
}

#[test]
fn an_uncertain_create_waits_for_the_original_reply_before_sending_the_key() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    fill(&mut app, "gpt-test", "");
    app.profile_submit();
    let (id, _) = sent_add(&recorder);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status: IntentStatus::Uncertain,
        action: None,
    })));
    nav(&mut app, Nav::Primary);
    assert!(recorder.take().is_empty());
    reply(
        &mut app,
        id,
        IntentReply::Profile(profile(master), Replayed::No),
    );
    assert!(matches!(
        key_mutation(only_intent(&recorder).1),
        Mutation::SetProfileSecret { .. }
    ));
}

#[test]
fn a_matching_profile_in_the_refetch_never_authorizes_storing_the_key() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    fill(&mut app, "gpt-test", "");
    app.profile_submit();
    let (id, original) = only_intent(&recorder);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status: IntentStatus::Failed(IntentFailure::Abandoned),
        action: None,
    })));
    nav(&mut app, Nav::Primary);
    let (read, intent) = only_intent(&recorder);
    assert_eq!(
        intent,
        Intent::Read(client_state::view::ReadRequest::ListProfiles(master))
    );
    let unrelated = profile(master);
    reply(
        &mut app,
        read,
        IntentReply::Profiles {
            profiles: vec![unrelated.clone()],
            title_profile: None,
            servers: Vec::new(),
        },
    );
    let (replay, sent) = only_intent(&recorder);
    assert_eq!(sent, original);
    assert_eq!(app.catalog.offers[&master].profiles, vec![unrelated]);
    fail(&mut app, replay, "name taken by another request");
    assert!(recorder.take().is_empty());
    assert!(key_kept(&app));
    assert!(app.layers.profiles().unwrap().editing.is_none());
}

#[test]
fn replay_recovers_the_profile_id_even_if_it_was_renamed_after_creation() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    fill(&mut app, "gpt-test", "");
    app.profile_submit();
    let (id, original) = only_intent(&recorder);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status: IntentStatus::Failed(IntentFailure::Abandoned),
        action: None,
    })));
    nav(&mut app, Nav::Primary);
    let (read, _) = only_intent(&recorder);
    reply(
        &mut app,
        read,
        IntentReply::Profiles {
            profiles: vec![],
            title_profile: None,
            servers: Vec::new(),
        },
    );
    let (replay, sent) = only_intent(&recorder);
    assert_eq!(sent, original);
    let actual = ProfileView {
        id: Q::new(master, ProfileId::from_bytes([18; 16])),
        name: "renamed externally".into(),
        revision: 3,
        ..profile(master)
    };
    reply(
        &mut app,
        replay,
        IntentReply::Profile(actual.clone(), Replayed::Yes),
    );
    assert!(matches!(key_mutation(only_intent(&recorder).1),
        Mutation::SetProfileSecret { profile, .. } if profile == *actual.id.id()));
}

#[test]
fn saved_openai_profile_model_check_is_profile_scoped_and_exact() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    let saved = profile(master);
    let profile_id = *saved.id.id();
    app.catalog
        .offers
        .entry(master)
        .or_default()
        .profiles
        .push(saved.clone());
    pm(&mut app, ProfilesMsg::Open);
    let owner = app.layers.profile_owner().unwrap();
    pm(
        &mut app,
        ProfilesMsg::CheckModels(owner, master, profile_id),
    );
    let (asked, intent) = only_intent(&recorder);
    assert_eq!(
        intent,
        Intent::Read(ReadRequest::ListLocalModels(master, profile_id))
    );
    assert_eq!(
        app.layers
            .profiles()
            .unwrap()
            .local_model_check
            .as_ref()
            .unwrap()
            .asked,
        Some(asked)
    );
    let check_revision = app
        .layers
        .profiles()
        .unwrap()
        .local_model_check
        .as_ref()
        .unwrap()
        .profile_revision;
    assert_eq!(check_revision, saved.revision);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: asked,
        status: IntentStatus::Completed(IntentReply::LocalModels(Box::new(LocalModelsView {
            profile_id,
            profile_revision: saved.revision,
            configured_model: saved.model.clone(),
            status: LocalModelListStatus::Listed,
            models: vec![LocalModelView {
                id: saved.model.clone(),
                context_window_tokens: Some(262144),
            }],
        }))),
        action: None,
    })));
    let check = app
        .layers
        .profiles()
        .unwrap()
        .local_model_check
        .as_ref()
        .unwrap();
    assert_eq!(check.result.as_ref().unwrap().models[0].id, saved.model);
    assert!(!check.failed);
}

#[test]
fn saved_model_check_is_discarded_after_same_model_profile_revision_changes() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    let saved = profile(master);
    let profile_id = *saved.id.id();
    app.catalog
        .offers
        .entry(master)
        .or_default()
        .profiles
        .push(saved.clone());
    pm(&mut app, ProfilesMsg::Open);
    let owner = app.layers.profile_owner().unwrap();
    pm(
        &mut app,
        ProfilesMsg::CheckModels(owner, master, profile_id),
    );
    let (asked, _) = only_intent(&recorder);
    app.catalog
        .offers
        .get_mut(&master)
        .unwrap()
        .profiles
        .iter_mut()
        .find(|listed| listed.id == saved.id)
        .unwrap()
        .revision += 1;
    assert!(app.layers.profiles().unwrap().local_model_check.is_some());
    drop(app.update(Message::Client(ClientEvent::Intent {
        id: asked,
        status: IntentStatus::Completed(IntentReply::LocalModels(Box::new(LocalModelsView {
            profile_id,
            profile_revision: saved.revision,
            configured_model: saved.model.clone(),
            status: LocalModelListStatus::Listed,
            models: vec![LocalModelView {
                id: saved.model.clone(),
                context_window_tokens: Some(262144),
            }],
        }))),
        action: None,
    })));
    assert!(app.layers.profiles().unwrap().local_model_check.is_none());
}

#[test]
fn runtime_stop_releases_pending_profiles_even_when_their_layer_is_suspended() {
    use crate::app::Layer;
    use crate::profiles::ProfileForm;

    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    fill(&mut app, "gpt-test", "");
    app.profile_submit();
    let (parent_intent, _) = sent_add(&recorder);
    let parent = app.layers.profile_owner().unwrap();
    let child = app
        .layers
        .push_child(
            parent,
            Layer::Profiles(Box::new(ProfileForm::adding(Some(master)))),
        )
        .unwrap();
    fill(&mut app, "gpt-new", "");
    app.profile_submit();
    sent_add(&recorder);

    drop(app.update(Message::RuntimeStopped));
    for owner in [parent, child] {
        let Some(Layer::Profiles(form)) = app.layers.layer(owner) else {
            panic!("a mounted form")
        };
        assert!(!form.submitting_request());
        assert!(!form.secret.is_blank());
        assert!(matches!(
            form.submission.as_ref().unwrap().current(),
            Some((
                _,
                PhaseState::Failed(Failure::Verify(SubmitIssue::CheckCreate(
                    IntentFailure::ConnectionLost
                )))
            ))
        ));
    }
    reply(
        &mut app,
        parent_intent,
        IntentReply::Profile(profile(master), Replayed::No),
    );
    assert!(recorder.take().is_empty());
}
