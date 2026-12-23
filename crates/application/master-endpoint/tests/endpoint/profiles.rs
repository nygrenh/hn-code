//! OpenRouter profiles over the wire: add, update, list, rejected settings, provider kinds
//! in `MasterInfo`, and a turn's cost and served model in `SessionEvents`.

use agent::{CatalogModelId, LocalModel, ModelEvent, ServedModel, TokenUsage, re_exports::PicoUsd};
use event_records::EventBody;
use protocol::{
    AddProfile, BaseUrlChoice, ClientBody, ContextWindowW, DeltaMode, ErrorCode, ErrorDetail,
    GetMasterInfo, ListLocalModels, ListProfiles, LocalModelListStatus, LocalModelW, LocalModels,
    OpenRouterSettingsW, ProfileInfo, ProfileParamsW, ProviderKindCode, QuantizationCode,
    ReasoningLevel, ReasoningModeCode, ReasoningVisibilityCode, ReasoningW, ServerBody, SortByCode,
    SortPartitionCode, SubId, UpdateProfile, WindowSourceCode, WireCodec, WireError,
};

use crate::{
    client::{Client, error},
    fixture::{Master, bounded, start_block, text},
    key, session,
    streaming::{events_until, subscribe, subscribed, turn_finished},
    turn,
};

fn settings() -> OpenRouterSettingsW {
    OpenRouterSettingsW {
        fallback_models: vec![String::from("openai/gpt-5")],
        order: vec![String::from("anthropic"), String::from("deepinfra/turbo")],
        only: Vec::new(),
        ignore: vec![String::from("together")],
        allow_fallbacks: Some(protocol::FallbackPolicyCode::DENY),
        require_parameters: Some(protocol::ParameterPolicyCode::REQUIRE),
        data_collection: Some(protocol::DataCollectionCode::DENY),
        zdr: Some(protocol::RetentionCode::ZERO_RETENTION_ONLY),
        quantizations: vec![QuantizationCode::FP8, QuantizationCode::BF16],
        sort: Some(SortByCode::THROUGHPUT),
        sort_partition: Some(SortPartitionCode::NONE),
        max_prompt_pico_usd: Some(5_000_000),
        max_completion_pico_usd: None,
        min_throughput_tps: Some(50),
        max_latency_ms: Some(2_000),
        ext: Vec::new(),
    }
}

fn window(tokens: u32, source: WindowSourceCode) -> ContextWindowW {
    ContextWindowW { tokens, source }
}

fn params(mode: ReasoningModeCode, effort: Option<ReasoningLevel>) -> ProfileParamsW {
    ProfileParamsW {
        context_window: Some(window(200_000, WindowSourceCode::CATALOGUE)),
        max_output_tokens: Some(8_192),
        temperature_milli: Some(700),
        reasoning: ReasoningW {
            mode,
            effort,
            budget_tokens: None,
            visibility: ReasoningVisibilityCode::HIDDEN,
        },
    }
}

fn add(kind: ProviderKindCode, openrouter: Option<OpenRouterSettingsW>) -> AddProfile {
    AddProfile {
        name: format!("p-{}", key()),
        provider_kind: kind,
        model: String::from("anthropic/claude-sonnet-4.5"),
        base_url: None,
        params: params(ReasoningModeCode::EFFORT, Some(ReasoningLevel::XHIGH)),
        openrouter,
        secret: None,
        idempotency_key: key(),
    }
}

fn update(profile: &ProfileInfo) -> UpdateProfile {
    UpdateProfile {
        profile_id: profile.profile_id,
        expected_revision: profile.revision,
        name: None,
        model: None,
        base_url: BaseUrlChoice::Keep,
        params: None,
        openrouter: None,
        idempotency_key: key(),
    }
}

async fn added(client: &mut Client, body: AddProfile) -> ProfileInfo {
    match client.request(ClientBody::AddProfile(body)).await {
        ServerBody::ProfileUpdated(updated) => updated.profile,
        other => panic!("profile not added: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_profile_check_reports_models_and_safe_diagnostics_in_both_codecs() {
    bounded(async {
        let master = Master::start().await;
        for codec in [WireCodec::Json, WireCodec::Postcard] {
            let mut client = Client::paired(&master, codec).await;
            let missing = client
                .request(ClientBody::ListLocalModels(ListLocalModels {
                    profile_id: id_base::ProfileId::from_bytes([0x5a; 16]),
                }))
                .await;
            assert_eq!(error(missing).code, ErrorCode::NOT_FOUND);

            let mut body = add(ProviderKindCode::OPENAI, None);
            body.params.reasoning.visibility = ReasoningVisibilityCode::SHOWN;
            let default = added(&mut client, body).await;
            let unsupported = models_for(&mut client, &default).await;
            assert_eq!(unsupported.status, LocalModelListStatus::UNSUPPORTED);
            assert!(unsupported.models.is_empty());

            let mut body = add(ProviderKindCode::OPENAI, None);
            body.params.reasoning.visibility = ReasoningVisibilityCode::SHOWN;
            body.model = "not-registered".to_owned();
            body.base_url = Some("http://127.0.0.1:30000/v1".to_owned());
            let local = added(&mut client, body).await;
            let id = CatalogModelId::try_new("qwen4-35b-a3b").unwrap();
            master
                .factory
                .provider
                .set_local_models(Ok(vec![LocalModel::try_new(id, Some(262_144)).unwrap()]));
            let models = models_for(&mut client, &local).await;
            assert_eq!(models.status, LocalModelListStatus::LISTED);
            assert_eq!(models.configured_model, "not-registered");
            assert_eq!(
                models.models,
                [LocalModelW {
                    id: "qwen4-35b-a3b".to_owned(),
                    context_window_tokens: Some(262_144),
                }]
            );
            master
                .factory
                .provider
                .set_local_models(Err(agent::ErrorKind::Authentication));
            let auth = models_for(&mut client, &local).await;
            assert_eq!(auth.status, LocalModelListStatus::AUTHENTICATION_FAILED);
            assert!(auth.models.is_empty());

            let mut change = update(&local);
            change.base_url = BaseUrlChoice::Set("http://127.0.0.1:31000/v1".to_owned());
            let revised = updated(&mut client, change).await;
            let report = models_for(&mut client, &revised).await;
            assert_ne!(auth.profile_revision, report.profile_revision);
            assert_eq!(auth.configured_model, report.configured_model);
        }
        master.stop().await;
    })
    .await;
}

async fn models_for(client: &mut Client, profile: &ProfileInfo) -> LocalModels {
    let response = client
        .request(ClientBody::ListLocalModels(ListLocalModels {
            profile_id: profile.profile_id,
        }))
        .await;
    let ServerBody::LocalModels(models) = response else {
        panic!("expected local models, got {response:?}");
    };
    assert_eq!(models.profile_id, profile.profile_id);
    assert_eq!(models.profile_revision, profile.revision);
    models
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn draft_profile_probe_uses_optional_key_and_creates_no_profile() {
    bounded(async {
        let master = Master::start().await;
        let id = CatalogModelId::try_new("local-model").unwrap();
        master
            .factory
            .provider
            .set_local_models(Ok(vec![LocalModel::try_new(id, Some(4096)).unwrap()]));
        for codec in [WireCodec::Json, WireCodec::Postcard] {
            let mut client = Client::paired(&master, codec).await;
            for (key, status) in [
                (Some("draft-fixture-key"), LocalModelListStatus::LISTED),
                (None, LocalModelListStatus::AUTHENTICATION_FAILED),
            ] {
                let result = client
                    .request(ClientBody::ProbeLocalModels(protocol::ProbeLocalModels {
                        base_url: "http://127.0.0.1:30000/v1".to_owned(),
                        secret: key
                            .map(|key| protocol::WriteOnlySecret::new(key.as_bytes().to_vec())),
                    }))
                    .await;
                let ServerBody::ProbedLocalModels(report) = result else {
                    panic!("expected draft model list, got {result:?}");
                };
                assert_eq!(report.status, status);
                assert_eq!(
                    report.models.first().map(|model| model.id.as_str()),
                    key.map(|_| "local-model")
                );
            }
            let profiles = client
                .request(ClientBody::ListProfiles(ListProfiles::default()))
                .await;
            assert!(matches!(profiles, ServerBody::ProfileList(list) if list.profiles.is_empty()));
        }
        master.stop().await;
    })
    .await;
}

async fn updated(client: &mut Client, body: UpdateProfile) -> ProfileInfo {
    match client.request(ClientBody::UpdateProfile(body)).await {
        ServerBody::ProfileUpdated(updated) => updated.profile,
        other => panic!("profile not updated: {other:?}"),
    }
}

fn invalid_field(error: &WireError) -> String {
    assert_eq!(error.code, ErrorCode::INVALID_REQUEST, "{error:?}");
    match error.detail().unwrap() {
        Some(ErrorDetail::InvalidRequest { field, .. }) => field,
        other => panic!("expected an invalid request, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn openrouter_profiles_round_trip_through_add_update_and_list() {
    bounded(async {
        let master = Master::start().await;
        for codec in [WireCodec::Json, WireCodec::Postcard] {
            let mut client = Client::paired(&master, codec).await;
            let profile = added(
                &mut client,
                add(ProviderKindCode::OPENROUTER, Some(settings())),
            )
            .await;
            assert_eq!(profile.provider_kind, ProviderKindCode::OPENROUTER);
            assert_eq!(profile.openrouter, Some(settings()));
            assert_eq!(
                profile.params,
                params(ReasoningModeCode::EFFORT, Some(ReasoningLevel::XHIGH))
            );

            // Settings are replaced whole; a missing partition takes `model`.
            let mut replaced = OpenRouterSettingsW {
                sort: Some(SortByCode::PRICE),
                ..OpenRouterSettingsW::default()
            };
            let mut change = update(&profile);
            change.model = Some(String::from("openai/gpt-5-mini"));
            change.base_url = BaseUrlChoice::Set(String::from("http://127.0.0.1:9/api"));
            change.params = Some(ProfileParamsW {
                reasoning: ReasoningW {
                    mode: ReasoningModeCode::BUDGET,
                    effort: None,
                    budget_tokens: Some(4_096),
                    visibility: ReasoningVisibilityCode::SHOWN,
                },
                ..ProfileParamsW::default()
            });
            change.openrouter = Some(replaced.clone());
            let changed = updated(&mut client, change).await;
            replaced.sort_partition = Some(SortPartitionCode::MODEL);
            assert_eq!(changed.openrouter, Some(replaced.clone()));
            assert_eq!(changed.model, "openai/gpt-5-mini");
            assert_eq!(changed.params.reasoning.budget_tokens, Some(4_096));
            assert_eq!(changed.revision, profile.revision + 1);

            let mut clear = update(&changed);
            clear.base_url = BaseUrlChoice::Clear;
            let cleared = updated(&mut client, clear).await;
            assert_eq!(cleared.base_url, None);
            assert_eq!(cleared.openrouter, Some(replaced));

            let listed = match client
                .request(ClientBody::ListProfiles(ListProfiles::default()))
                .await
            {
                ServerBody::ProfileList(list) => list,
                other => panic!("expected profiles, got {other:?}"),
            };
            let found = listed
                .profiles
                .iter()
                .find(|listed| listed.profile_id == profile.profile_id)
                .unwrap();
            assert_eq!(found, &cleared);
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_profile_settings_name_the_wire_field() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let mut cases: Vec<(AddProfile, &str)> = Vec::new();

        cases.push((add(ProviderKindCode::new(77), None), "provider_kind"));
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.openrouter.as_mut().unwrap().order = vec![String::from("Bad Slug")];
        cases.push((body, "openrouter.order"));
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.openrouter.as_mut().unwrap().only = vec![String::from("together")];
        cases.push((body, "openrouter.ignore"));
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.openrouter.as_mut().unwrap().quantizations = vec![QuantizationCode::new(42)];
        cases.push((body, "openrouter.quantizations"));
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.openrouter.as_mut().unwrap().fallback_models =
            vec![String::from("a/b"), String::from("a/b")];
        cases.push((body, "openrouter.fallback_models"));
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.openrouter.as_mut().unwrap().max_latency_ms = Some(0);
        cases.push((body, "openrouter.max_latency_ms"));
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.params.reasoning.mode = ReasoningModeCode::new(9);
        cases.push((body, "params.reasoning.mode"));
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.params.reasoning.visibility = ReasoningVisibilityCode::new(9);
        cases.push((body, "params.reasoning.visibility"));
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.params.reasoning.effort = Some(ReasoningLevel::new(99));
        cases.push((body, "params.reasoning.effort"));
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.params.context_window = Some(window(0, WindowSourceCode::USER));
        cases.push((body, "params.context_window.tokens"));
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.params.context_window = Some(window(8_192, WindowSourceCode::new(9)));
        cases.push((body, "params.context_window.source"));
        for (body, field) in cases {
            let rejected = error(client.request(ClientBody::AddProfile(body)).await);
            assert_eq!(invalid_field(&rejected), field);
        }

        // OpenRouter settings cannot be applied to an OpenAI profile.
        let mut openai = add(ProviderKindCode::OPENAI, None);
        openai.params = ProfileParamsW::default();
        let profile = added(&mut client, openai).await;
        assert_eq!(profile.openrouter, None);
        let mut change = update(&profile);
        change.openrouter = Some(OpenRouterSettingsW::default());
        let rejected = error(client.request(ClientBody::UpdateProfile(change)).await);
        assert_eq!(invalid_field(&rejected), "provider_kind");
        // Kind rules run in the domain: OpenAI cannot use `xhigh`, and an OpenRouter
        // fallback cannot repeat the primary model.
        let mut change = update(&profile);
        change.params = Some(params(
            ReasoningModeCode::EFFORT,
            Some(ReasoningLevel::XHIGH),
        ));
        let rejected = error(client.request(ClientBody::UpdateProfile(change)).await);
        assert_eq!(invalid_field(&rejected), "reasoning");
        let routed = added(
            &mut client,
            add(ProviderKindCode::OPENROUTER, Some(settings())),
        )
        .await;
        let mut change = update(&routed);
        change.model = Some(String::from("openai/gpt-5"));
        let rejected = error(client.request(ClientBody::UpdateProfile(change)).await);
        assert_eq!(invalid_field(&rejected), "fallback_models");
        let mut change = update(&profile);
        change.expected_revision = 0;
        let rejected = error(client.request(ClientBody::UpdateProfile(change)).await);
        assert_eq!(invalid_field(&rejected), "expected_revision");
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn adds_breaking_a_kind_rule_are_invalid_requests() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let mut cases: Vec<(AddProfile, &str)> = Vec::new();
        let mut body = add(ProviderKindCode::OPENROUTER, Some(settings()));
        body.model = String::from("openai/gpt-5");
        cases.push((body, "fallback_models"));
        let mut body = add(ProviderKindCode::OPENAI, None);
        body.params = params(ReasoningModeCode::EFFORT, Some(ReasoningLevel::HIGH));
        cases.push((body, "reasoning"));
        let mut body = add(ProviderKindCode::OPENAI, None);
        body.params = params(ReasoningModeCode::BUDGET, None);
        body.params.reasoning.budget_tokens = Some(4_096);
        body.params.reasoning.visibility = ReasoningVisibilityCode::SHOWN;
        cases.push((body, "reasoning"));
        for (body, field) in cases {
            let rejected = error(client.request(ClientBody::AddProfile(body)).await);
            assert_eq!(invalid_field(&rejected), field);
        }
        let listed = match client
            .request(ClientBody::ListProfiles(ListProfiles::default()))
            .await
        {
            ServerBody::ProfileList(list) => list,
            other => panic!("expected profiles, got {other:?}"),
        };
        assert!(listed.profiles.is_empty(), "{listed:?}");
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn compatible_profiles_keep_explicit_extended_efforts_over_the_wire() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        for level in [ReasoningLevel::XHIGH, ReasoningLevel::MAX] {
            let mut body = add(ProviderKindCode::OPENAI, None);
            body.params = params(ReasoningModeCode::EFFORT, Some(level));
            body.params.reasoning.visibility = ReasoningVisibilityCode::SHOWN;
            let profile = added(&mut client, body).await;
            assert_eq!(profile.params.reasoning.effort, Some(level));
        }
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn master_info_lists_provider_kinds_with_labels() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let info = match client
            .request(ClientBody::GetMasterInfo(GetMasterInfo::default()))
            .await
        {
            ServerBody::MasterInfo(info) => info,
            other => panic!("expected master info, got {other:?}"),
        };
        let kinds: Vec<_> = info
            .provider_kinds
            .iter()
            .map(|kind| (kind.kind, kind.label.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                (ProviderKindCode::OPENAI, "OpenAI-compatible"),
                (ProviderKindCode::OPENROUTER, "OpenRouter"),
            ]
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_reports_provider_cost_and_the_served_model_in_session_events() {
    bounded(async {
        let master = Master::start().await;
        master.factory.provider.push(vec![
            start_block(),
            text("hi"),
            crate::fixture::Step::Event(ModelEvent::Served {
                model: ServedModel::try_new("openai/gpt-5").unwrap(),
                provider: None,
            }),
            crate::fixture::Step::Event(ModelEvent::Usage(TokenUsage {
                input: 10,
                output: 5,
                cost: Some(PicoUsd::from_pico(4_200_000_000)),
                upstream_cost: Some(PicoUsd::from_pico(1_000)),
                ..TokenUsage::default()
            })),
            crate::fixture::Step::Event(ModelEvent::Finish {
                reason: agent::FinishReason::EndTurn,
            }),
        ]);
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let session = session(&master, &mut client).await;
        let sub = SubId(7);
        subscribed(&mut client, sub, subscribe(session, None, DeltaMode::Off)).await;
        assert!(matches!(
            client.request(turn(session, "hello")).await,
            ServerBody::Enqueued(_)
        ));
        let mut events = Vec::new();
        events_until(&mut client, sub, &mut events, turn_finished).await;
        let bodies: Vec<EventBody> = events.iter().map(crate::streaming::body).collect();
        let call = bodies
            .iter()
            .find_map(|body| match body {
                EventBody::ModelCallCompleted(call) => Some(call),
                _ => None,
            })
            .expect("a model call completed");
        assert_eq!(call.usage.cost, Some(PicoUsd::from_pico(4_200_000_000)));
        assert_eq!(call.usage.upstream_cost, Some(PicoUsd::from_pico(1_000)));
        assert_eq!(
            call.served_model.as_ref().map(|model| model.as_str()),
            Some("openai/gpt-5")
        );
        let Some(EventBody::TurnFinished(finished)) = bodies.last() else {
            panic!("the turn finished last");
        };
        assert_eq!(finished.usage.cost, Some(PicoUsd::from_pico(4_200_000_000)));
        master.stop().await;
    })
    .await;
}
