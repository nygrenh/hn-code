//! OpenRouter profiles: routing and reasoning become the add mutation, local
//! checks refuse what the master would.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ProfileId};
use client_state::view::{
    BaseUrlChange, ClientEvent, ContextWindow, CostView, DataCollection, FallbackPolicy, Intent,
    IntentFailure, IntentId, IntentReply, IntentStatus, Mutation, OpenRouterView, ParameterPolicy,
    ProfileParams, ProfileView, ProviderKind, ProviderView, Q, Quantization, ReasoningChoice,
    ReasoningLevel, ReasoningVisibility, Replayed, Retention, RpcCode, RpcFailure,
    RpcFailureDetail, SortBy, SortPartition, WindowSource,
};

use crate::app::{App, Message};
use crate::profiles::{
    KindChoice, ParamsMsg, PartitionChoice, ProfilesMsg, ReasoningMode, RoutingMsg, SortChoice, Tri,
};

use super::profiles::openai;
use super::{Recorder, demo, reply};

pub(super) fn pm(app: &mut App, m: ProfilesMsg) {
    drop(app.update(Message::Profiles(m)));
}

pub(super) fn routing(app: &mut App, m: RoutingMsg) {
    pm(app, ProfilesMsg::Routing(m));
}

pub(super) fn params(app: &mut App, m: ParamsMsg) {
    pm(app, ProfilesMsg::Params(m));
}

pub(super) fn openrouter() -> KindChoice {
    KindChoice(ProviderKind::OpenRouter, "OpenRouter".into())
}

pub(super) fn only_mutation(recorder: &Recorder) -> (IntentId, Mutation) {
    let mut sent: Vec<_> = recorder
        .take()
        .into_iter()
        .filter(|(_, intent)| matches!(intent, Intent::MutateKeyed { .. }))
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    match sent.remove(0) {
        (id, Intent::MutateKeyed { mutation: m, .. }) => (id, m),
        other => panic!("a mutation, got {other:?}"),
    }
}

/// The demo with the form filled for an OpenRouter profile with full routing.
fn filled() -> (App, std::sync::Arc<Recorder>) {
    let (mut app, recorder) = demo();
    super::profiles::add(&mut app);
    pm(&mut app, ProfilesMsg::Name("routed".into()));
    pm(&mut app, ProfilesMsg::Kind(openrouter()));
    pm(
        &mut app,
        ProfilesMsg::Secret(crate::connection::SecretText::new("fixture-key".into())),
    );
    pm(&mut app, ProfilesMsg::Model("anthropic/claude-x".into()));
    params(&mut app, ParamsMsg::ContextWindow("200000".into()));
    params(&mut app, ParamsMsg::Mode(ReasoningMode::Budget));
    params(&mut app, ParamsMsg::Budget("2048".into()));
    params(&mut app, ParamsMsg::Hidden(true));
    pm(&mut app, ProfilesMsg::AddFallback("openai/gpt-x".into()));
    pm(&mut app, ProfilesMsg::AddFallback("google/gemini-x".into()));
    for m in [
        RoutingMsg::Order("anthropic, amazon-bedrock".into()),
        RoutingMsg::Ignore("deepinfra".into()),
        RoutingMsg::AllowFallbacks(Tri::Deny),
        RoutingMsg::RequireParameters(true),
        RoutingMsg::DataCollection(Tri::Deny),
        RoutingMsg::Zdr(true),
        RoutingMsg::Quantizations("fp8, bf16".into()),
        RoutingMsg::Sort(SortChoice(Some(SortBy::Throughput))),
        RoutingMsg::Partition(PartitionChoice(Some(SortPartition::None))),
        RoutingMsg::MaxPrompt("$3".into()),
        RoutingMsg::MaxCompletion("15.5".into()),
        RoutingMsg::MinThroughput("50".into()),
        RoutingMsg::MaxLatency("2000".into()),
    ] {
        routing(&mut app, m);
    }
    recorder.take();
    (app, recorder)
}

pub(super) fn expected_routing() -> OpenRouterView {
    OpenRouterView {
        fallback_models: vec!["openai/gpt-x".into(), "google/gemini-x".into()],
        order: vec!["anthropic".into(), "amazon-bedrock".into()],
        only: vec![],
        ignore: vec!["deepinfra".into()],
        allow_fallbacks: Some(FallbackPolicy::Deny),
        require_parameters: Some(ParameterPolicy::Require),
        data_collection: Some(DataCollection::Deny),
        zdr: Some(Retention::ZeroRetentionOnly),
        quantizations: vec![Quantization::Fp8, Quantization::Bf16],
        sort: Some(SortBy::Throughput),
        sort_partition: Some(SortPartition::None),
        // Dollars per million tokens, stored per token.
        max_prompt_price: Some(CostView::from_pico(3_000_000)),
        max_completion_price: Some(CostView::from_pico(15_500_000)),
        min_throughput_tps: Some(50),
        max_latency_ms: Some(2000),
    }
}

pub(super) fn expected_params() -> ProfileParams {
    ProfileParams {
        context_window: Some(ContextWindow {
            tokens: 200_000,
            source: WindowSource::User,
        }),
        max_output_tokens: None,
        temperature_milli: None,
        reasoning: ReasoningChoice::Budget(2048),
        reasoning_visibility: ReasoningVisibility::Hidden,
    }
}

#[test]
fn an_openrouter_profile_sends_its_routing_and_reasoning() {
    let (mut app, recorder) = filled();
    let master = app.model.masters[0].id;
    drop(app.view());
    app.profile_submit();
    let (_, add) = only_mutation(&recorder);
    assert_eq!(
        add,
        Mutation::AddProfile {
            master,
            name: "routed".into(),
            provider: ProviderView::OpenRouter(Box::new(expected_routing())),
            model: "anthropic/claude-x".into(),
            base_url: None,
            params: expected_params(),
            secret: None,
        }
    );
}

#[test]
fn an_openai_profile_sends_no_routing_and_effort_reasoning() {
    let (mut app, recorder) = demo();
    super::profiles::add(&mut app);
    pm(&mut app, ProfilesMsg::Name("plain".into()));
    pm(&mut app, ProfilesMsg::Kind(openai()));
    pm(&mut app, ProfilesMsg::Model("gpt-x".into()));
    routing(&mut app, RoutingMsg::Only("ignored-for-openai".into()));
    params(&mut app, ParamsMsg::Mode(ReasoningMode::Effort));
    params(&mut app, ParamsMsg::Effort(ReasoningLevel::Low));
    params(&mut app, ParamsMsg::MaxOutput("4096".into()));
    app.profile_submit();
    let (_, add) = only_mutation(&recorder);
    let Mutation::AddProfile {
        provider, params, ..
    } = add
    else {
        panic!("an add");
    };
    assert_eq!(provider, ProviderView::OpenAi);
    assert_eq!(
        params.reasoning,
        ReasoningChoice::Effort(ReasoningLevel::Low)
    );
    assert_eq!(params.max_output_tokens, Some(4096));
    assert_eq!(params.reasoning_visibility, ReasoningVisibility::Shown);
}

#[test]
fn switching_to_openai_drops_hidden_but_keeps_supported_effort() {
    let (mut app, _recorder) = filled();
    params(&mut app, ParamsMsg::Mode(ReasoningMode::Effort));
    params(&mut app, ParamsMsg::Effort(ReasoningLevel::Max));
    params(&mut app, ParamsMsg::Hidden(true));
    pm(&mut app, ProfilesMsg::Kind(openai()));
    let draft = &&app.layers.profiles().unwrap().params;
    assert!(!draft.hidden);
    assert_eq!(draft.effort, ReasoningLevel::Max);
}

/// A named edit that makes the filled form invalid.
type Breakage = (&'static str, fn(&mut App));

#[test]
fn invalid_routing_and_reasoning_are_refused_locally() {
    let cases: [Breakage; 8] = [
        ("only and ignore overlap", |app| {
            routing(app, RoutingMsg::Only("deepinfra".into()));
        }),
        ("fallback equals the model", |app| {
            pm(app, ProfilesMsg::AddFallback("anthropic/claude-x".into()));
        }),
        ("bad slug", |app| {
            routing(app, RoutingMsg::Order("Bad Slug".into()))
        }),
        ("bad price", |app| {
            routing(app, RoutingMsg::MaxPrompt("-1".into()))
        }),
        ("too precise price", |app| {
            routing(app, RoutingMsg::MaxPrompt("0.0000001".into()));
        }),
        ("unknown quantization", |app| {
            routing(app, RoutingMsg::Quantizations("fp7".into()));
        }),
        ("zero budget", |app| {
            params(app, ParamsMsg::Budget("0".into()))
        }),
        ("zero latency", |app| {
            routing(app, RoutingMsg::MaxLatency("0".into()))
        }),
    ];
    for (what, break_it) in cases {
        let (mut app, recorder) = filled();
        break_it(&mut app);
        app.profile_submit();
        assert!(recorder.take().is_empty(), "{what}");
        let form = app.layers.profiles().unwrap();
        assert!(form.note.is_some(), "{what}");
    }
}

#[test]
fn an_openai_profile_refuses_budget_and_hidden_reasoning() {
    for m in [
        ParamsMsg::Mode(ReasoningMode::Budget),
        ParamsMsg::Hidden(true),
    ] {
        let (mut app, recorder) = demo();
        super::profiles::add(&mut app);
        pm(&mut app, ProfilesMsg::Name("plain".into()));
        pm(&mut app, ProfilesMsg::Kind(openai()));
        pm(&mut app, ProfilesMsg::Model("gpt-x".into()));
        params(&mut app, ParamsMsg::Budget("100".into()));
        params(&mut app, m.clone());
        app.profile_submit();
        assert!(recorder.take().is_empty(), "{m:?}");
    }
}

#[test]
fn a_form_without_a_provider_is_refused() {
    let (mut app, recorder) = demo();
    super::profiles::add(&mut app);
    pm(&mut app, ProfilesMsg::Name("x".into()));
    pm(&mut app, ProfilesMsg::Model("m".into()));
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
    assert!(note.starts_with("Choose a provider"), "{note}");
}
