//! The profile wizard's state machine: steps, skips, validation, back, keys.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{
    ClientEvent, Intent, IntentReply, IntentStatus, LocalModelListStatus, LocalModelView,
    ModelParam, ProbedLocalModelsView, ProviderKind, ReasoningBudgetSupport, ReasoningRequirement,
    ReasoningSupportView,
};

use crate::app::App;
use crate::profiles::{Field, ParamsMsg, ProfilesMsg, ReasoningMode, Step};
use crate::wizard::Nav;

use super::demo;
use super::models::model;
use super::openrouter::openrouter;
use super::profiles::{add, fill, key_kept, nav, openai, pm, profile};

fn offered(app: &mut App) {
    let master = app.model.masters[0].id;
    app.catalog.offers.entry(master).or_default().provider_kinds = vec![
        (ProviderKind::OpenAi, "OpenAI-compatible".into()),
        (ProviderKind::OpenRouter, "OpenRouter".into()),
    ];
    super::seed_offers(app, master);
}

fn steps(app: &App) -> Vec<Step> {
    app.layers.profiles().unwrap().steps.clone()
}

fn current(app: &App) -> Step {
    app.layers.profiles().unwrap().current_step()
}

fn blocked(app: &App) -> Option<String> {
    let form = app.layers.profiles()?;
    app.profile_blocked(form)
}

#[test]
fn provider_kinds_show_loading_failed_then_a_recommended_default() {
    let (mut app, _) = demo();
    let master = app.model.masters[0].id;
    add(&mut app);
    assert!(blocked(&app).unwrap().contains("Loading providers"));
    drop(app.view());
    super::read_reply(
        &mut app,
        client_state::view::ReadRequest::GetMasterInfo(master),
        Err(client_state::view::IntentFailure::Timeout),
    );
    assert!(blocked(&app).unwrap().contains("Could not read"));
    drop(app.view());
    std::sync::Arc::make_mut(&mut app.model)
        .reads
        .remove(&client_state::view::ReadRequest::GetMasterInfo(master));
    offered(&mut app);
    pm(&mut app, ProfilesMsg::ShowKey(false));
    assert_eq!(
        app.layers.profiles().unwrap().kind,
        Some(ProviderKind::OpenRouter)
    );
    assert_eq!(blocked(&app), None);
    drop(app.view());
}

#[test]
fn local_discovery_selects_reported_model_and_ignores_stale_results() {
    let (mut app, recorder) = demo();
    let master = app.model.masters[0].id;
    offered(&mut app);
    add(&mut app);
    pm(&mut app, ProfilesMsg::LocalServer);
    pm(&mut app, ProfilesMsg::Name("local".into()));
    pm(&mut app, ProfilesMsg::Model("manual-id".into()));
    pm(
        &mut app,
        ProfilesMsg::Params(ParamsMsg::MaxOutput("777".into())),
    );
    pm(
        &mut app,
        ProfilesMsg::Secret(crate::connection::SecretText::new("local-key".into())),
    );
    pm(&mut app, ProfilesMsg::ProbeLocalModels);
    let (asked, intent) = super::profiles::only_intent(&recorder);
    let Intent::ProbeLocalModels {
        master: asked_master,
        base_url,
        secret,
    } = intent
    else {
        panic!("expected a local endpoint probe");
    };
    assert_eq!(asked_master, master);
    assert_eq!(base_url, client_state::view::NINFER_LOCAL_BASE_URL);
    assert!(secret.is_some());

    drop(app.update(crate::app::Message::Client(ClientEvent::Intent {
        id: asked,
        status: IntentStatus::Completed(IntentReply::ProbedLocalModels(Box::new(
            ProbedLocalModelsView {
                status: LocalModelListStatus::Listed,
                models: vec![LocalModelView {
                    id: "local-model".into(),
                    context_window_tokens: Some(65_536),
                }],
            },
        ))),
        action: None,
    })));
    pm(
        &mut app,
        ProfilesMsg::LocalModel(LocalModelView {
            id: "local-model".into(),
            context_window_tokens: Some(65_536),
        }),
    );
    let form = app.layers.profiles().unwrap();
    assert_eq!(form.model, "local-model");
    assert_eq!(form.params.max_output, "777");
    assert_eq!(form.params.context_window, "");
    assert_eq!(form.reported_context, Some(65_536));

    pm(&mut app, ProfilesMsg::UseReportedContext(true));
    assert_eq!(
        app.layers.profiles().unwrap().params.context_window,
        "65536"
    );
    pm(
        &mut app,
        ProfilesMsg::BaseUrl("http://127.0.0.1:8000/v1".into()),
    );
    assert_eq!(app.layers.profiles().unwrap().params.context_window, "");
    assert!(app.layers.profiles().unwrap().local_probe_result.is_none());
    pm(
        &mut app,
        ProfilesMsg::Params(ParamsMsg::ContextWindow("60000".into())),
    );
    pm(
        &mut app,
        ProfilesMsg::BaseUrl("http://127.0.0.1:9000/v1".into()),
    );
    assert_eq!(
        app.layers.profiles().unwrap().params.context_window,
        "60000"
    );
    pm(
        &mut app,
        ProfilesMsg::BaseUrl("http://127.0.0.1:8000/v1".into()),
    );
    drop(app.update(crate::app::Message::Client(ClientEvent::Intent {
        id: asked,
        status: IntentStatus::Completed(IntentReply::ProbedLocalModels(Box::new(
            ProbedLocalModelsView {
                status: LocalModelListStatus::Listed,
                models: vec![LocalModelView {
                    id: "stale-model".into(),
                    context_window_tokens: None,
                }],
            },
        ))),
        action: None,
    })));
    let form = app.layers.profiles().unwrap();
    assert!(form.local_probe_result.is_none());
    assert_eq!(form.model, "local-model");
    assert_eq!(form.base_url, "http://127.0.0.1:8000/v1");
}

#[test]
fn steps_follow_the_provider_and_the_picked_model() {
    let (mut app, _) = demo();
    offered(&mut app);
    add(&mut app);
    pm(&mut app, ProfilesMsg::Kind(openrouter()));
    assert_eq!(
        steps(&app),
        [
            Step::Provider,
            Step::Connection,
            Step::Model,
            Step::Reasoning,
            Step::Routing,
            Step::Name,
            Step::Review
        ]
    );
    pm(&mut app, ProfilesMsg::Kind(openai()));
    assert!(!steps(&app).contains(&Step::Routing));
    pm(&mut app, ProfilesMsg::Kind(openrouter()));
    let form = app.layers.profiles_mut().unwrap();
    let mut plain = model("a/plain", 1000);
    form.search.models = vec![plain.clone()];
    plain.reasoning = Some(ReasoningSupportView {
        mandatory: ReasoningRequirement::Optional,
        efforts: vec![],
        budget: ReasoningBudgetSupport::Unsupported,
    });
    plain.id = "a/thinker".into();
    form.search.models.push(plain);
    pm(&mut app, ProfilesMsg::PickModel("a/plain".into()));
    assert!(!steps(&app).contains(&Step::Reasoning));
    pm(&mut app, ProfilesMsg::PickModel("a/thinker".into()));
    assert!(steps(&app).contains(&Step::Reasoning));
    // A typed id the catalogue does not know keeps the step.
    pm(&mut app, ProfilesMsg::Model("my/own".into()));
    assert!(steps(&app).contains(&Step::Reasoning));
    // Skipped reasoning is never sent.
    pm(&mut app, ProfilesMsg::PickModel("a/plain".into()));
    pm(
        &mut app,
        ProfilesMsg::Params(ParamsMsg::Mode(ReasoningMode::Off)),
    );
    let form = app.layers.profiles().unwrap();
    assert_eq!(form.effective_params().mode, ReasoningMode::Default);
}

#[test]
fn a_blocked_primary_stays_and_shows_the_reason_and_the_field_error() {
    let (mut app, recorder) = demo();
    offered(&mut app);
    add(&mut app);
    pm(&mut app, ProfilesMsg::Kind(openrouter()));
    nav(&mut app, Nav::Primary);
    assert_eq!(current(&app), Step::Connection);
    // OpenRouter needs a key.
    let why = blocked(&app).unwrap();
    assert!(why.contains("OpenRouter API key"), "{why}");
    nav(&mut app, Nav::Primary);
    assert_eq!(current(&app), Step::Connection);
    let form = app.layers.profiles().unwrap();
    assert!(form.flow.attempted());
    assert_eq!(
        app.profile_issue(form, Step::Connection, Field::Key),
        Some(why)
    );
    drop(app.view());
    assert!(recorder.take().is_empty());
}

#[test]
fn back_keeps_every_value_and_the_key() {
    let (mut app, recorder) = demo();
    offered(&mut app);
    fill(&mut app, "gpt-test", "https://llm.example");
    pm(
        &mut app,
        ProfilesMsg::Params(ParamsMsg::MaxOutput("512".into())),
    );
    for expected in [Step::Connection, Step::Model, Step::Reasoning, Step::Name] {
        nav(&mut app, Nav::Primary);
        assert_eq!(current(&app), expected);
    }
    nav(&mut app, Nav::Primary);
    assert_eq!(current(&app), Step::Review);
    for _ in 0..4 {
        nav(&mut app, Nav::Back);
    }
    assert_eq!(current(&app), Step::Connection);
    let form = app.layers.profiles().unwrap();
    assert_eq!(form.model, "gpt-test");
    assert_eq!(form.base_url, "https://llm.example");
    assert_eq!(form.params.max_output, "512");
    assert!(key_kept(&app));
    assert!(recorder.take().is_empty());
    assert!(!format!("{app:?}").contains(super::profiles::KEY));
}

#[test]
fn enter_on_the_review_creates_the_profile() {
    let (mut app, recorder) = demo();
    offered(&mut app);
    fill(&mut app, "gpt-test", "");
    for _ in 0..5 {
        nav(&mut app, Nav::Primary);
    }
    assert_eq!(current(&app), Step::Review);
    drop(app.view());
    assert_eq!(blocked(&app), None);
    nav(&mut app, Nav::Primary);
    let (_, intent) = super::profiles::only_intent(&recorder);
    assert!(matches!(
        intent,
        Intent::MutateKeyed {
            mutation: client_state::view::Mutation::AddProfile { .. },
            ..
        }
    ));
}

#[test]
fn review_edit_jumps_back_and_the_review_shows_what_blocks() {
    let (mut app, _) = demo();
    offered(&mut app);
    fill(&mut app, "gpt-test", "");
    for _ in 0..5 {
        nav(&mut app, Nav::Primary);
    }
    pm(&mut app, ProfilesMsg::Model(String::new()));
    let why = blocked(&app).unwrap();
    assert!(why.contains("model"), "{why}");
    nav(&mut app, Nav::Edit(2));
    assert_eq!(current(&app), Step::Model);
    drop(app.view());
}

#[test]
fn escape_asks_before_discarding_a_draft() {
    let (mut app, _) = demo();
    add(&mut app);
    let list = app.layers.profile_parent().unwrap();
    nav(&mut app, Nav::Esc);
    assert_eq!(app.layers.focus_key(), Some(list));
    assert!(!app.layers.profiles().unwrap().wizard);
    add(&mut app);
    pm(&mut app, ProfilesMsg::Model("gpt".into()));
    nav(&mut app, Nav::Esc);
    assert!(app.layers.confirmation().is_some());
    let keep_editing = app.layers.focus_key().unwrap();
    drop(app.update(crate::app::Message::Confirm(
        crate::app::ConfirmMsg::KeepEditing(keep_editing),
    )));
    assert!(app.layers.profiles().is_some());
    nav(&mut app, Nav::Cancel);
    let discard = app.layers.focus_key().unwrap();
    drop(app.update(crate::app::Message::Confirm(
        crate::app::ConfirmMsg::Discard(discard),
    )));
    assert_eq!(app.layers.focus_key(), Some(list));
    assert!(!app.layers.profiles().unwrap().wizard);
}

#[test]
fn the_name_follows_the_model_until_typed() {
    let (mut app, _) = demo();
    add(&mut app);
    pm(&mut app, ProfilesMsg::Model("openai/gpt-4o".into()));
    assert_eq!(app.layers.profiles().unwrap().name, "gpt-4o");
    pm(&mut app, ProfilesMsg::Name("mine".into()));
    pm(&mut app, ProfilesMsg::Model("openai/other".into()));
    assert_eq!(app.layers.profiles().unwrap().name, "mine");
    pm(&mut app, ProfilesMsg::Name(String::new()));
    pm(&mut app, ProfilesMsg::Model("openai/third".into()));
    assert_eq!(app.layers.profiles().unwrap().name, "third");
}

#[test]
fn fields_have_their_own_messages() {
    let (mut app, _) = demo();
    offered(&mut app);
    fill(&mut app, "gpt-test", "ftp://x");
    let issue =
        |app: &App, step, field| app.profile_issue(app.layers.profiles().unwrap(), step, field);
    assert!(
        issue(&app, Step::Connection, Field::BaseUrl)
            .unwrap()
            .contains("http")
    );
    pm(&mut app, ProfilesMsg::BaseUrl(String::new()));
    pm(
        &mut app,
        ProfilesMsg::Params(ParamsMsg::ContextWindow("abc".into())),
    );
    assert!(
        issue(&app, Step::Model, Field::Limits)
            .unwrap()
            .contains("number")
    );
    pm(
        &mut app,
        ProfilesMsg::Params(ParamsMsg::ContextWindow("8000".into())),
    );
    pm(
        &mut app,
        ProfilesMsg::Params(ParamsMsg::Mode(ReasoningMode::Budget)),
    );
    assert!(issue(&app, Step::Reasoning, Field::Reasoning).is_some());
    pm(&mut app, ProfilesMsg::Name("   ".into()));
    assert!(issue(&app, Step::Name, Field::Name).is_some());
    // A name already listed on the master is refused.
    let master = app.model.masters[0].id;
    let listed = client_state::view::ProfileView {
        name: "Taken".into(),
        ..profile(master)
    };
    app.catalog.offers.entry(master).or_default().profiles = vec![listed];
    pm(&mut app, ProfilesMsg::Name("taken".into()));
    assert!(
        issue(&app, Step::Name, Field::Name)
            .unwrap()
            .contains("already exists")
    );
}

#[test]
fn every_step_draws() {
    let (mut app, _) = demo();
    offered(&mut app);
    add(&mut app);
    pm(&mut app, ProfilesMsg::Kind(openrouter()));
    pm(&mut app, ProfilesMsg::Model("a/b".into()));
    pm(
        &mut app,
        ProfilesMsg::Secret(crate::connection::SecretText::new("k".into())),
    );
    pm(&mut app, ProfilesMsg::Manual(true));
    pm(&mut app, ProfilesMsg::Limits(true));
    pm(&mut app, ProfilesMsg::Advanced(true));
    pm(&mut app, ProfilesMsg::AddFallback("c/d".into()));
    pm(&mut app, ProfilesMsg::ShowKey(true));
    for _ in 0..steps(&app).len() {
        drop(app.view());
        nav(&mut app, Nav::Primary);
        nav(&mut app, Nav::Primary);
    }
    drop(app.view());
    pm(&mut app, ProfilesMsg::Kind(openai()));
    drop(app.view());
}

#[test]
fn the_only_reported_model_is_selected_unless_one_was_typed() {
    let listed = |ids: &[&str]| {
        IntentReply::ProbedLocalModels(Box::new(ProbedLocalModelsView {
            status: LocalModelListStatus::Listed,
            models: ids
                .iter()
                .map(|id| LocalModelView {
                    id: (*id).into(),
                    context_window_tokens: None,
                })
                .collect(),
        }))
    };
    for (typed, reported, want) in [
        ("", &["only"][..], "only"),
        ("", &["one", "two"][..], ""),
        ("mine", &["only"][..], "mine"),
    ] {
        let (mut app, recorder) = demo();
        offered(&mut app);
        add(&mut app);
        pm(&mut app, ProfilesMsg::LocalServer);
        pm(&mut app, ProfilesMsg::Model(typed.into()));
        pm(&mut app, ProfilesMsg::ProbeLocalModels);
        let (asked, _) = super::profiles::only_intent(&recorder);
        super::reply(&mut app, asked, listed(reported));
        assert_eq!(app.layers.profiles().unwrap().model, want, "{reported:?}");
    }
}
