//! Provider kinds, OpenRouter profile settings, the model catalogue and usage cost.

use event_records::re_exports::PicoUsd;
use event_records::{BoundedText, ExtList, ModelCallCompleted, ModelCallStatus, Usage};
use hn_code_client_state::view::{
    BaseUrlChange, CatalogFreshness, CatalogRefresh, CivilDate, ContextWindow, CostView,
    FailureClass, FallbackPolicy, Intent, IntentFailure, IntentReply, IntentStatus,
    LocalModelListStatus, MAX_MODEL_PAGE, ModelPageView, ModelParam, ModelTarget, ModelsQuery,
    Mutation, MutationKind, OpenRouterView, PageReset, PriceView, ProfileParams, ProfileView,
    ProviderKind, ProviderView, Quantization, ReadRequest, ReasoningChoice, ReasoningLevel,
    ReasoningVisibility, SecretBytes, SortBy, WindowSource, format_usd,
};
use id_base::ProfileId;
use protocol::{
    CatalogStale, ClientBody, ContextWindowW, FallbackPolicyCode, HasSecret,
    LocalModelListStatus as WireLocalModelListStatus, LocalModelW, LocalModels, MasterInfo,
    ModelInfoW, ModelPage, ModelParamCode, OpenRouterSettingsW, PageReset as WireReset, PageToken,
    PriceKind, PriceW, ProfileInfo, ProfileList, ProfileParamsW, ProviderKindCode, ProviderKindW,
    QuantizationCode, ReasoningLevel as WireLevel, ReasoningModeCode, ReasoningVisibilityCode,
    ReasoningW, RefreshCatalog, ServerBody, SessionEvents, SortByCode, UnixMillis,
    WindowSourceCode, WireActor, WireBytes,
};

use crate::common::{Chain, Harness, SESSION, TURN, master, sends, statuses, turn_started};
use crate::fixtures::request;

const PROFILE: ProfileId = ProfileId::from_bytes([7; 16]);

fn settings_w() -> OpenRouterSettingsW {
    OpenRouterSettingsW {
        fallback_models: vec![String::from("anthropic/claude-sonnet-4.5")],
        order: vec![String::from("openai"), String::from("azure")],
        ignore: vec![String::from("deepinfra")],
        allow_fallbacks: Some(FallbackPolicyCode::DENY),
        quantizations: vec![QuantizationCode::FP8, QuantizationCode::UNKNOWN],
        sort: Some(SortByCode::THROUGHPUT),
        max_prompt_pico_usd: Some(2_000_000),
        max_latency_ms: Some(900),
        ..OpenRouterSettingsW::default()
    }
}

fn profile_info(kind: ProviderKindCode, openrouter: Option<OpenRouterSettingsW>) -> ProfileInfo {
    ProfileInfo {
        profile_id: PROFILE,
        name: String::from("router"),
        provider_kind: kind,
        model: String::from("openai/gpt-5"),
        base_url: None,
        server: hn_code_client_state::re_exports::ServerAddress::of_url("http://localhost:1")
            .expect("server"),
        params: ProfileParamsW {
            context_window: Some(ContextWindowW {
                tokens: 400_000,
                source: WindowSourceCode::CATALOGUE,
            }),
            max_output_tokens: Some(8_000),
            temperature_milli: None,
            reasoning: ReasoningW {
                mode: ReasoningModeCode::EFFORT,
                effort: Some(WireLevel::XHIGH),
                budget_tokens: None,
                visibility: ReasoningVisibilityCode::HIDDEN,
            },
        },
        openrouter,
        has_secret: HasSecret::Yes,
        used_by_sessions: 0,
        revision: 3,
        updated_by: WireActor::Master,
        updated_at_ms: UnixMillis(1),
        ext: Vec::new(),
    }
}

#[test]
fn an_unknown_window_source_is_kept() {
    let mut info = profile_info(ProviderKindCode::OPENAI, None);
    info.params.context_window = Some(ContextWindowW {
        tokens: 1_000,
        source: WindowSourceCode::new(99),
    });
    let profiles = listed(vec![info]);
    assert_eq!(
        profiles[0].params.context_window,
        Some(ContextWindow {
            tokens: 1_000,
            source: WindowSource::Unknown(99)
        })
    );
}

/// The status a `ListProfiles` read ends with when answered by `profiles`.
fn list_profiles(profiles: Vec<ProfileInfo>) -> IntentStatus {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::ListProfiles(master())));
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::ListProfiles(_)));
    let effects = harness.reply(
        corr,
        ServerBody::ProfileList(ProfileList {
            profiles,
            title_profile: None,
            servers: Vec::new(),
        }),
    );
    let found = statuses(&effects, id);
    let [status] = found.as_slice() else {
        panic!("one status");
    };
    (*status).clone()
}

fn listed(profiles: Vec<ProfileInfo>) -> Vec<ProfileView> {
    match list_profiles(profiles) {
        IntentStatus::Completed(IntentReply::Profiles { profiles, .. }) => profiles,
        other => panic!("profiles, got {other:?}"),
    }
}

#[test]
fn openrouter_profile_settings_and_reasoning_reach_the_view() {
    let [profile] = listed(vec![profile_info(
        ProviderKindCode::OPENROUTER,
        Some(settings_w()),
    )])
    .try_into()
    .unwrap();
    assert_eq!(profile.provider.kind(), ProviderKind::OpenRouter);
    let settings = profile.provider.openrouter().unwrap();
    assert_eq!(settings.fallback_models, ["anthropic/claude-sonnet-4.5"]);
    assert_eq!(settings.order, ["openai", "azure"]);
    assert_eq!(settings.ignore, ["deepinfra"]);
    assert_eq!(settings.allow_fallbacks, Some(FallbackPolicy::Deny));
    assert_eq!(
        settings.quantizations,
        [Quantization::Fp8, Quantization::NotReported]
    );
    assert_eq!(settings.sort, Some(SortBy::Throughput));
    assert_eq!(
        settings.max_prompt_price,
        Some(CostView::from_pico(2_000_000))
    );
    assert_eq!(settings.max_latency_ms, Some(900));
    assert_eq!(
        profile.params.context_window,
        Some(ContextWindow {
            tokens: 400_000,
            source: WindowSource::Catalogue
        })
    );
    assert_eq!(
        profile.params.reasoning,
        ReasoningChoice::Effort(ReasoningLevel::XHigh)
    );
    assert_eq!(
        profile.params.reasoning_visibility,
        ReasoningVisibility::Hidden
    );
}

#[test]
fn an_unknown_provider_kind_is_kept_for_display() {
    let [profile] = listed(vec![profile_info(ProviderKindCode::new(9), None)])
        .try_into()
        .unwrap();
    assert_eq!(profile.provider, ProviderView::Unknown(9));
    assert_eq!(profile.provider.kind().wire_name(), "unknown");
}

#[test]
fn settings_that_do_not_match_the_kind_are_a_malformed_response() {
    for (kind, settings) in [
        (ProviderKindCode::OPENAI, Some(settings_w())),
        (ProviderKindCode::OPENROUTER, None),
        (ProviderKindCode::new(9), Some(settings_w())),
    ] {
        assert_eq!(
            list_profiles(vec![profile_info(kind, settings)]),
            IntentStatus::Failed(IntentFailure::MalformedResponse),
            "{kind:?}"
        );
    }
}

#[test]
fn a_known_reasoning_mode_without_its_value_is_a_malformed_response() {
    let mut info = profile_info(ProviderKindCode::OPENAI, None);
    info.params.reasoning.effort = None;
    assert_eq!(
        list_profiles(vec![info]),
        IntentStatus::Failed(IntentFailure::MalformedResponse)
    );
    let mut budget = profile_info(ProviderKindCode::OPENAI, None);
    budget.params.reasoning = ReasoningW {
        mode: ReasoningModeCode::BUDGET,
        ..ReasoningW::default()
    };
    assert_eq!(
        list_profiles(vec![budget]),
        IntentStatus::Failed(IntentFailure::MalformedResponse)
    );
    let mut unknown = profile_info(ProviderKindCode::OPENAI, None);
    unknown.params.reasoning.mode = ReasoningModeCode::new(40);
    let [profile] = listed(vec![unknown]).try_into().unwrap();
    assert_eq!(profile.params.reasoning, ReasoningChoice::Unknown(40));
}

#[test]
fn master_info_lists_provider_kinds_as_codes() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::GetMasterInfo(master())));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::GetMasterInfo(_))
    });
    let effects = harness.reply(
        corr,
        ServerBody::MasterInfo(MasterInfo {
            master_id: master(),
            name: String::from("m"),
            provider_kinds: vec![
                ProviderKindW {
                    kind: ProviderKindCode::OPENROUTER,
                    label: String::from("OpenRouter"),
                },
                ProviderKindW {
                    kind: ProviderKindCode::new(12),
                    label: String::from("Later"),
                },
            ],
            modes: Vec::new(),
            tools: Vec::new(),
            caps: protocol::MasterCaps {
                max_executing_sessions: 1,
                max_processes: 1,
            },
            ext: Vec::new(),
        }),
    );
    let [IntentStatus::Completed(IntentReply::MasterInfo(info))] =
        statuses(&effects, id).as_slice()
    else {
        panic!("master info");
    };
    assert_eq!(
        info.provider_kinds,
        [
            (ProviderKind::OpenRouter, String::from("OpenRouter")),
            (ProviderKind::Unknown(12), String::from("Later")),
        ]
    );
}

fn openrouter_view() -> OpenRouterView {
    OpenRouterView {
        fallback_models: vec![String::from("x/y")],
        only: vec![String::from("openai")],
        quantizations: vec![Quantization::Bf16],
        sort: Some(SortBy::Price),
        max_completion_price: Some(CostView::from_pico(9)),
        ..OpenRouterView::default()
    }
}

#[test]
fn add_profile_sends_the_kind_settings_and_reasoning() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(Intent::Mutate(Mutation::AddProfile {
        master: master(),
        name: String::from("router"),
        provider: ProviderView::OpenRouter(Box::new(openrouter_view())),
        model: String::from("openai/gpt-5"),
        base_url: None,
        params: ProfileParams {
            context_window: Some(ContextWindow {
                tokens: 1_000,
                source: WindowSource::Server,
            }),
            reasoning: ReasoningChoice::Budget(2_048),
            reasoning_visibility: ReasoningVisibility::Hidden,
            ..ProfileParams::default()
        },
        secret: None,
    }));
    let (_, body) = request(&effects, |body| matches!(body, ClientBody::AddProfile(_)));
    let ClientBody::AddProfile(body) = body else {
        panic!("add profile");
    };
    assert_eq!(body.provider_kind, ProviderKindCode::OPENROUTER);
    let settings = body.openrouter.as_ref().unwrap();
    assert_eq!(settings.fallback_models, ["x/y"]);
    assert_eq!(settings.only, ["openai"]);
    assert_eq!(settings.quantizations, [QuantizationCode::BF16]);
    assert_eq!(settings.sort, Some(SortByCode::PRICE));
    assert_eq!(settings.max_completion_pico_usd, Some(9));
    assert_eq!(
        body.params.context_window,
        Some(ContextWindowW {
            tokens: 1_000,
            source: WindowSourceCode::SERVER
        })
    );
    assert_eq!(
        body.params.reasoning,
        ReasoningW {
            mode: ReasoningModeCode::BUDGET,
            effort: None,
            budget_tokens: Some(2_048),
            visibility: ReasoningVisibilityCode::HIDDEN,
        }
    );
}

#[test]
fn an_openai_profile_is_sent_without_settings() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(Intent::Mutate(Mutation::AddProfile {
        master: master(),
        name: String::from("p"),
        provider: ProviderView::OpenAi,
        model: String::from("gpt-5"),
        base_url: None,
        params: ProfileParams {
            reasoning: ReasoningChoice::Effort(ReasoningLevel::Minimal),
            ..ProfileParams::default()
        },
        secret: None,
    }));
    let (_, ClientBody::AddProfile(body)) =
        request(&effects, |body| matches!(body, ClientBody::AddProfile(_)))
    else {
        panic!("add profile");
    };
    assert_eq!(body.provider_kind, ProviderKindCode::OPENAI);
    assert_eq!(body.openrouter, None);
    assert_eq!(body.params.reasoning.mode, ReasoningModeCode::EFFORT);
    assert_eq!(body.params.reasoning.effort, Some(WireLevel::MINIMAL));
}

fn update_profile(name: Option<&str>) -> Mutation {
    Mutation::UpdateProfile {
        master: master(),
        profile: PROFILE,
        expected_revision: 3,
        name: name.map(str::to_owned),
        model: None,
        base_url: BaseUrlChange::Clear,
        params: None,
        openrouter: Some(Box::new(openrouter_view())),
    }
}

#[test]
fn update_profile_sends_the_whole_settings_and_its_reply_is_the_profile() {
    let mutation = update_profile(Some("renamed"));
    assert_eq!(mutation.kind(), MutationKind::UpdateProfile);
    assert_eq!((mutation.master(), mutation.session()), (master(), None));
    assert!(!mutation.carries_secret());
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Mutate(mutation));
    let (corr, ClientBody::UpdateProfile(body)) = request(&effects, |body| {
        matches!(body, ClientBody::UpdateProfile(_))
    }) else {
        panic!("update profile");
    };
    assert_eq!(body.profile_id, PROFILE);
    assert_eq!(body.expected_revision, 3);
    assert_eq!(body.name.as_deref(), Some("renamed"));
    assert_eq!(body.base_url, protocol::BaseUrlChoice::Clear);
    assert_eq!(body.params, None);
    assert_eq!(body.openrouter.as_ref().unwrap().only, ["openai"]);
    let effects = harness.reply(
        corr,
        ServerBody::ProfileUpdated(protocol::ProfileUpdated {
            profile: profile_info(ProviderKindCode::OPENROUTER, Some(settings_w())),
            replayed: protocol::Replayed::No,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).last(),
        Some(IntentStatus::Completed(IntentReply::Profile(view, _)))
            if view.provider.kind() == ProviderKind::OpenRouter
    ));
}

#[test]
fn an_update_profile_out_of_bounds_is_refused_before_sending() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Mutate(update_profile(Some(""))));
    assert!(sends(&effects).is_empty());
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Failed(IntentFailure::InvalidRequest { .. })]
    ));
}

fn price(kind: PriceKind, pico_usd: u64) -> PriceW {
    PriceW { kind, pico_usd }
}

fn model(id: &str) -> ModelInfoW {
    ModelInfoW {
        id: id.to_owned(),
        name: id.to_uppercase(),
        context_length: Some(200_000),
        max_completion_tokens: None,
        prompt_pico_usd: price(PriceKind::FIXED, 3_000_000),
        completion_pico_usd: price(PriceKind::FREE, 0),
        cache_read_pico_usd: Some(price(PriceKind::DYNAMIC, 0)),
        cache_write_pico_usd: None,
        reasoning_pico_usd: Some(price(PriceKind::new(7), 5)),
        request_pico_usd: None,
        params: vec![ModelParamCode::TOOLS, ModelParamCode::new(99)],
        reasoning: None,
        input: Vec::new(),
        expires_on: Some(String::from("2028-02-29")),
        ext: Vec::new(),
    }
}

fn page(models: Vec<ModelInfoW>, next: Option<&[u8]>, reset: WireReset) -> ServerBody {
    ServerBody::ModelPage(ModelPage {
        models,
        next: next.map(|token| PageToken::new(WireBytes::new(token.to_vec()))),
        total: 3,
        generation: 5,
        fetched_at_ms: UnixMillis(1_000),
        stale: CatalogStale::STALE,
        reset,
        ext: Vec::new(),
    })
}

fn query(after: Option<hn_code_client_state::view::PageCursor>) -> ModelsQuery {
    ModelsQuery {
        provider: ProviderKind::OpenRouter,
        text: Some(String::from("gpt")),
        require: vec![ModelParam::Tools],
        refresh: CatalogRefresh::Refresh,
        after,
        limit: MAX_MODEL_PAGE,
    }
}

/// Sends `query`, answers with `reply` and returns the sent body and the status.
fn list_models(
    harness: &mut Harness,
    query: ModelsQuery,
    reply: ServerBody,
) -> (protocol::ListModels, IntentStatus) {
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::ListModels(master(), query)));
    let (corr, ClientBody::ListModels(sent)) =
        request(&effects, |body| matches!(body, ClientBody::ListModels(_)))
    else {
        panic!("list models");
    };
    let sent = sent.clone();
    let effects = harness.reply(corr, reply);
    let found = statuses(&effects, id);
    let [status] = found.as_slice() else {
        panic!("one status");
    };
    (sent, (*status).clone())
}

fn models_reply(status: IntentStatus) -> ModelPageView {
    match status {
        IntentStatus::Completed(IntentReply::Models(page)) => *page,
        other => panic!("a model page, got {other:?}"),
    }
}

#[test]
fn local_model_read_is_profile_scoped_and_surfaces_typed_status_and_rows() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::ListLocalModels(
        master(),
        PROFILE,
    )));
    let (corr, ClientBody::ListLocalModels(sent)) = request(&effects, |body| {
        matches!(body, ClientBody::ListLocalModels(_))
    }) else {
        panic!("list local models");
    };
    assert_eq!(sent.profile_id, PROFILE);
    let effects = harness.reply(
        corr,
        ServerBody::LocalModels(LocalModels {
            profile_id: PROFILE,
            profile_revision: 1,
            configured_model: String::from("qwen4-35b-a3b"),
            status: WireLocalModelListStatus::LISTED,
            models: vec![LocalModelW {
                id: String::from("qwen4-35b-a3b"),
                context_window_tokens: Some(262_144),
            }],
        }),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Completed(IntentReply::LocalModels(models))] = found.as_slice() else {
        panic!("one local model result");
    };
    assert_eq!(models.profile_id, PROFILE);
    assert_eq!(models.profile_revision, 1);
    assert_eq!(models.configured_model, "qwen4-35b-a3b");
    assert_eq!(models.status, LocalModelListStatus::Listed);
    assert_eq!(models.models.len(), 1);
    assert_eq!(models.models[0].context_window_tokens, Some(262_144));
}

#[test]
fn unsaved_local_model_probe_is_ready_only_one_shot_and_redacted() {
    let intent = Intent::ProbeLocalModels {
        master: master(),
        base_url: String::from("http://127.0.0.1:30000/v1"),
        secret: Some(SecretBytes::new(b"key-secret".to_vec())),
    };
    let debug = format!("{intent:?}");
    assert!(!debug.contains("30000"));
    assert!(!debug.contains("key-secret"));
    let ordinary_debug = format!(
        "{:?}",
        Intent::Read(ReadRequest::ListLocalModels(master(), PROFILE))
    );
    assert!(ordinary_debug.contains("ListLocalModels"));

    let mut inactive = Harness::new();
    inactive.add_master(None);
    let (id, effects) = inactive.intent(intent);
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Failed(IntentFailure::NotConnected)]
    ));
    assert!(
        effects
            .iter()
            .all(|effect| !matches!(effect, hn_code_client_state::Effect::Send { .. }))
    );
    assert!(inactive.state.outbox(master()).is_empty());

    let mut ready = Harness::ready();
    let (id, effects) = ready.intent(Intent::ProbeLocalModels {
        master: master(),
        base_url: String::from("http://127.0.0.1:30000/v1"),
        secret: Some(SecretBytes::new(b"key-secret".to_vec())),
    });
    let (corr, ClientBody::ProbeLocalModels(sent)) = request(&effects, |body| {
        matches!(body, ClientBody::ProbeLocalModels(_))
    }) else {
        panic!("probe request")
    };
    assert_eq!(sent.base_url, "http://127.0.0.1:30000/v1");
    assert!(sent.secret.is_some());
    assert!(ready.state.outbox(master()).is_empty());
    let effects = ready.reply(
        corr,
        ServerBody::ProbedLocalModels(protocol::ProbedLocalModels {
            status: WireLocalModelListStatus::LISTED,
            models: vec![LocalModelW {
                id: String::from("qwen"),
                context_window_tokens: Some(32768),
            }],
        }),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Completed(IntentReply::ProbedLocalModels(view))] = found.as_slice() else {
        panic!("probe result")
    };
    assert_eq!(view.status, LocalModelListStatus::Listed);
    assert_eq!(view.models[0].context_window_tokens, Some(32768));
    assert!(ready.state.outbox(master()).is_empty());
}

#[test]
fn refreshing_a_catalogue_preserves_the_previously_loaded_page() {
    use hn_code_client_state::view::{Fetch, RemoteSource};

    let mut harness = Harness::ready();
    let refresh = query(None);
    let cached = ModelsQuery {
        refresh: CatalogRefresh::Cached,
        ..refresh.clone()
    };
    let cached_request = ReadRequest::ListModels(master(), cached.clone());
    let refresh_request = ReadRequest::ListModels(master(), refresh);
    list_models(
        &mut harness,
        cached,
        page(vec![model("a/one")], None, WireReset::CONTINUED),
    );
    let loaded = harness.state.requests().remote(&cached_request);
    assert!(matches!(
        loaded.value.as_deref(),
        Some(IntentReply::Models(_))
    ));

    harness.intent(Intent::Read(refresh_request.clone()));
    let fetching = harness.state.requests().remote(&cached_request);
    assert_eq!(fetching.fetch, Fetch::InFlight);
    assert_eq!(fetching.value, loaded.value);
    assert_eq!(fetching, harness.state.requests().remote(&refresh_request));

    harness.intent(Intent::Disconnect(master()));
    let stale = harness.state.requests().remote(&refresh_request);
    assert_eq!(stale.fetch, Fetch::Failed(IntentFailure::ConnectionLost));
    assert_eq!(stale.source, RemoteSource::Cache);
    assert_eq!(stale.value, loaded.value);
}

#[test]
fn list_models_pages_with_the_cursor_and_surfaces_a_reset() {
    let mut harness = Harness::ready();
    let (sent, status) = list_models(
        &mut harness,
        query(None),
        page(
            vec![model("a/one")],
            Some(b"cursor-1"),
            WireReset::CONTINUED,
        ),
    );
    assert_eq!(sent.provider_kind, ProviderKindCode::OPENROUTER);
    assert_eq!(sent.query.as_deref(), Some("gpt"));
    assert_eq!(sent.require, [ModelParamCode::TOOLS]);
    assert_eq!(sent.refresh, RefreshCatalog::REFRESH);
    assert_eq!(sent.after, None);
    assert_eq!(sent.limit, MAX_MODEL_PAGE);
    let first = models_reply(status);
    assert_eq!(first.freshness, CatalogFreshness::Stale);
    assert_eq!(first.reset, PageReset::Continued);
    assert_eq!((first.total, first.generation), (3, 5));
    let model = &first.models[0];
    assert_eq!(model.id, "a/one");
    assert!(model.supports(ModelParam::Tools));
    assert_eq!(model.params[1], ModelParam::Unknown(99));
    assert_eq!(
        model.pricing.prompt,
        PriceView::Fixed(CostView::from_pico(3_000_000))
    );
    assert_eq!(model.pricing.completion, PriceView::Free);
    assert_eq!(model.pricing.cache_read, Some(PriceView::Dynamic));
    assert_eq!(model.pricing.reasoning, Some(PriceView::Unknown(7)));
    assert_eq!(model.expires_on, CivilDate::parse("2028-02-29"));

    let (sent, status) = list_models(
        &mut harness,
        query(first.next.clone()),
        page(vec![model_with("b/two")], None, WireReset::RESET),
    );
    assert_eq!(sent.after.unwrap().as_bytes(), b"cursor-1");
    let second = models_reply(status);
    assert_eq!(second.reset, PageReset::Reset);
    assert_eq!(second.next, None);
}

fn model_with(id: &str) -> ModelInfoW {
    ModelInfoW {
        expires_on: None,
        ..model(id)
    }
}

#[test]
fn a_malformed_catalogue_entry_fails_the_page() {
    let fixed_zero = ModelInfoW {
        prompt_pico_usd: price(PriceKind::FIXED, 0),
        ..model("a")
    };
    let free_amount = ModelInfoW {
        cache_read_pico_usd: Some(price(PriceKind::FREE, 1)),
        ..model("a")
    };
    let bad_date = ModelInfoW {
        expires_on: Some(String::from("2027-02-29")),
        ..model("a")
    };
    for bad in [fixed_zero, free_amount, bad_date] {
        let mut harness = Harness::ready();
        let (_, status) = list_models(
            &mut harness,
            query(None),
            page(vec![bad], None, WireReset::CONTINUED),
        );
        assert_eq!(
            status,
            IntentStatus::Failed(IntentFailure::MalformedResponse)
        );
    }
}

#[test]
fn a_model_page_limit_out_of_range_is_refused_before_sending() {
    for limit in [0, MAX_MODEL_PAGE + 1] {
        let mut harness = Harness::ready();
        let (id, effects) = harness.intent(Intent::Read(ReadRequest::ListModels(
            master(),
            ModelsQuery {
                limit,
                ..query(None)
            },
        )));
        assert!(sends(&effects).is_empty());
        assert!(matches!(
            statuses(&effects, id).as_slice(),
            [IntentStatus::Failed(IntentFailure::InvalidRequest { field })] if field == "limit"
        ));
    }
    let mut offline = Harness::new();
    offline.add_master(None);
    let (id, effects) =
        offline.intent(Intent::Read(ReadRequest::ListModels(master(), query(None))));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::NotConnected)]
    );
}

fn call(round: u32, cost: Option<u64>, served: Option<&str>) -> event_records::EventBody {
    ModelCallCompleted {
        turn_id: TURN,
        round,
        status: ModelCallStatus::Ok,
        finish_reason: None,
        error_class: None,
        usage: Usage {
            input: 10,
            output: 2,
            reasoning: 1,
            cost: cost.map(PicoUsd::from_pico),
            upstream_cost: None,
            ..Usage::default()
        },
        latency_ms: 1,
        first_event_ms: None,
        served_model: served.map(|model| BoundedText::new(model).unwrap()),
        served_provider: served.map(|_| BoundedText::new("Azure").unwrap()),
        replay: None,
        intent_count: 0,
        ext: ExtList::empty(),
    }
    .into()
}

#[test]
fn round_costs_sum_into_the_turn_and_the_served_model_is_kept() {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    let events = vec![
        chain.genesis(master()),
        chain.event(turn_started(TURN, None, None)),
        chain.event(call(1, None, None)),
        chain.event(call(2, Some(4_000), Some("openai/gpt-5-mini"))),
        chain.event(call(3, Some(u64::MAX), None)),
    ];
    harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }));
    let view = harness.session_view();
    let turn = view.turn(TURN).unwrap();
    assert_eq!(turn.usage.input, 30);
    assert_eq!(turn.usage.reasoning, 3);
    assert_eq!(turn.usage.cost, Some(CostView::from_pico(u64::MAX)));
    assert_eq!(turn.usage.upstream_cost, None);
    assert_eq!(turn.rounds.len(), 3);
    assert_eq!(turn.rounds[0].usage.cost, None);
    assert_eq!(turn.rounds[1].usage.cost, Some(CostView::from_pico(4_000)));
    assert_eq!(turn.rounds[1].served_provider.as_deref(), Some("Azure"));
    assert_eq!(turn.served_model(), Some("openai/gpt-5-mini"));
}

#[test]
fn format_usd_table() {
    let pico_per_usd = 1_000_000_000_000_u64;
    for (pico, text) in [
        (0, "$0.00"),
        (1, "$0.000000000001"),
        (4_200_000_000, "$0.0042"),
        (123_456_789, "$0.0001235"),
        (500_000_000_000, "$0.50"),
        (999_960_000_000, "$1.00"),
        (pico_per_usd, "$1.00"),
        (12_345 * pico_per_usd / 1_000, "$12.35"),
        (u64::MAX, "$18446744.07"),
    ] {
        assert_eq!(format_usd(CostView::from_pico(pico)), text, "{pico}");
        assert_eq!(CostView::from_pico(pico).to_string(), text);
    }
}

#[test]
fn prices_per_million_tokens() {
    assert_eq!(
        PriceView::Fixed(CostView::from_pico(3_000_000)).per_million(),
        Some(CostView::from_pico(3_000_000_000_000))
    );
    assert_eq!(PriceView::Free.per_million(), Some(CostView::default()));
    assert_eq!(PriceView::Dynamic.per_million(), None);
    assert_eq!(
        PriceView::Fixed(CostView::from_pico(u64::MAX)).per_million(),
        Some(CostView::from_pico(u64::MAX))
    );
}

#[test]
fn civil_dates_are_checked_against_the_calendar() {
    let date = CivilDate::parse("2024-02-29").unwrap();
    assert_eq!((date.year(), date.month(), date.day()), (2024, 2, 29));
    assert_eq!(date.to_string(), "2024-02-29");
    for bad in [
        "2023-02-29",
        "1900-02-29",
        "2024-13-01",
        "2024-04-31",
        "2024-00-10",
        "2024-01-00",
        "2024-1-01",
        "2024/01/01",
        "+024-01-01",
        "2024-01-01x",
    ] {
        assert_eq!(CivilDate::parse(bad), None, "{bad}");
    }
}

#[test]
fn billing_is_a_known_failure_class() {
    assert_eq!(FailureClass::from_code(16), FailureClass::ProviderBilling);
    assert_eq!(
        FailureClass::ProviderBilling.wire_name(),
        "provider_billing"
    );
    assert_eq!(ReasoningLevel::from_code(6), ReasoningLevel::Max);
    assert_eq!(
        FailureClass::from_code(17),
        FailureClass::ProviderModelUnavailable
    );
    assert_eq!(
        FailureClass::ProviderModelUnavailable.wire_name(),
        "provider_model_unavailable"
    );
}

#[test]
fn only_a_window_a_person_set_survives_a_new_model_or_address() {
    let window = |tokens, source| Some(ContextWindow { tokens, source });
    let old = ModelTarget::new("a", Some("http://one/v1"));
    let moves = [
        ModelTarget::new("b", Some("http://one/v1")),
        ModelTarget::new("a", Some("http://two/v1")),
        ModelTarget::new("a", None),
    ];
    let user = window(1_000, WindowSource::User);
    let reported = window(2_000, WindowSource::Server);
    for next in &moves {
        assert_eq!(old.window_after(next, user, None), user);
        assert_eq!(old.window_after(next, user, reported), user);
        assert_eq!(old.window_after(next, None, reported), reported);
        for source in [WindowSource::Catalogue, WindowSource::Server] {
            let current = window(1_000, source);
            assert_eq!(old.window_after(next, current, None), None);
            assert_eq!(old.window_after(next, current, reported), reported);
        }
    }
    let same = ModelTarget::new(" a ", Some("http://one/v1 "));
    for source in [
        WindowSource::User,
        WindowSource::Catalogue,
        WindowSource::Server,
    ] {
        let current = window(1_000, source);
        assert_eq!(old.window_after(&same, current, None), current);
    }
    assert_eq!(
        ModelTarget::new("a", Some(" ")),
        ModelTarget::new("a", None)
    );
}
