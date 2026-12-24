//! `Validate` negatives of profile, OpenRouter and model-catalogue DTOs.
use hn_code_protocol::re_exports::*;
use hn_code_protocol::*;

use crate::samples::*;
use crate::validate::{K, ext_over, key, rejects};

use BoundReason::{Malformed, OutOfRange, TooLong, TooMany, TooShort};

fn add_profile() -> AddProfile {
    AddProfile {
        name: s(1),
        provider_kind: ProviderKindCode::OPENAI,
        model: s(1),
        base_url: None,
        params: ProfileParamsW::default(),
        openrouter: None,
        secret: None,
        idempotency_key: key(),
    }
}

fn update_profile() -> UpdateProfile {
    UpdateProfile {
        profile_id: ProfileId::from_bytes(K),
        expected_revision: 0,
        name: None,
        model: None,
        base_url: BaseUrlChoice::Keep,
        params: None,
        openrouter: None,
        idempotency_key: key(),
    }
}

#[test]
fn profile_kinds_reject_values_past_their_bounds() {
    rejects(
        &ProfileInfo {
            model: s(129),
            ..profile()
        },
        "model",
        TooLong,
    );
    rejects(
        &ProfileInfo {
            base_url: Some(s(513)),
            ..profile()
        },
        "base_url",
        TooLong,
    );
    rejects(
        &ProfileList {
            profiles: vec![profile(); 129],
            title_profile: None,
            servers: Vec::new(),
        },
        "profiles",
        TooMany,
    );
    rejects(
        &AddProfile {
            secret: Some(WriteOnlySecret::new(Vec::new())),
            ..add_profile()
        },
        "secret",
        TooShort,
    );
    rejects(
        &UpdateProfile {
            base_url: BaseUrlChoice::Set(String::new()),
            ..update_profile()
        },
        "base_url",
        TooShort,
    );
}

#[test]
fn openrouter_settings_are_present_iff_the_kind_is_openrouter() {
    add_profile().validate().expect("openai without settings");
    AddProfile {
        provider_kind: ProviderKindCode::OPENROUTER,
        openrouter: Some(OpenRouterSettingsW::default()),
        ..add_profile()
    }
    .validate()
    .expect("openrouter with settings");
    let mismatched = [
        (ProviderKindCode::OPENROUTER, None),
        (
            ProviderKindCode::OPENAI,
            Some(OpenRouterSettingsW::default()),
        ),
        (
            ProviderKindCode::new(99),
            Some(OpenRouterSettingsW::default()),
        ),
    ];
    for (provider_kind, openrouter) in mismatched {
        rejects(
            &AddProfile {
                provider_kind,
                openrouter: openrouter.clone(),
                ..add_profile()
            },
            "openrouter",
            Malformed,
        );
        rejects(
            &ProfileInfo {
                provider_kind,
                openrouter,
                ..profile()
            },
            "openrouter",
            Malformed,
        );
    }
}

#[test]
fn openrouter_settings_reject_values_past_their_bounds() {
    let base = OpenRouterSettingsW::default;
    let cases = [
        (
            OpenRouterSettingsW {
                fallback_models: vec![s(1); MAX_FALLBACK_MODELS + 1],
                ..base()
            },
            "openrouter.fallback_models",
            TooMany,
        ),
        (
            OpenRouterSettingsW {
                fallback_models: vec![s(129)],
                ..base()
            },
            "openrouter.fallback_models",
            TooLong,
        ),
        (
            OpenRouterSettingsW {
                fallback_models: vec![String::new()],
                ..base()
            },
            "openrouter.fallback_models",
            TooShort,
        ),
        (
            OpenRouterSettingsW {
                order: vec![s(1); MAX_PROVIDER_SLUGS + 1],
                ..base()
            },
            "openrouter.order",
            TooMany,
        ),
        (
            OpenRouterSettingsW {
                only: vec![s(MAX_PROVIDER_SLUG + 1)],
                ..base()
            },
            "openrouter.only",
            TooLong,
        ),
        (
            OpenRouterSettingsW {
                ignore: vec![String::new()],
                ..base()
            },
            "openrouter.ignore",
            TooShort,
        ),
        (
            OpenRouterSettingsW {
                quantizations: vec![QuantizationCode::FP8; MAX_QUANTIZATIONS + 1],
                ..base()
            },
            "openrouter.quantizations",
            TooMany,
        ),
        (
            OpenRouterSettingsW {
                sort_partition: Some(SortPartitionCode::MODEL),
                ..base()
            },
            "openrouter.sort_partition",
            Malformed,
        ),
        (
            OpenRouterSettingsW {
                ext: ext_over(MAX_EXT_ENTRIES + 1, 0),
                ..base()
            },
            "ext",
            TooMany,
        ),
    ];
    for (settings, field, reason) in cases {
        rejects(&settings, field, reason);
        rejects(
            &UpdateProfile {
                openrouter: Some(settings),
                ..update_profile()
            },
            field,
            reason,
        );
    }
    openrouter().validate().expect("maximal settings");
}

fn params(
    mode: ReasoningModeCode,
    effort: Option<ReasoningLevel>,
    budget_tokens: Option<u32>,
) -> ProfileParamsW {
    ProfileParamsW {
        reasoning: ReasoningW {
            mode,
            effort,
            budget_tokens,
            visibility: ReasoningVisibilityCode::HIDDEN,
        },
        ..ProfileParamsW::default()
    }
}

#[test]
fn reasoning_fields_must_match_the_mode() {
    let high = Some(ReasoningLevel::HIGH);
    for valid in [
        params(ReasoningModeCode::DEFAULT, None, None),
        params(ReasoningModeCode::OFF, None, None),
        params(ReasoningModeCode::EFFORT, high, None),
        params(ReasoningModeCode::BUDGET, None, Some(1)),
        params(ReasoningModeCode::new(99), high, Some(1)),
    ] {
        valid.validate().expect("consistent reasoning");
    }
    let cases = [
        (
            params(ReasoningModeCode::EFFORT, None, None),
            "reasoning.effort",
        ),
        (
            params(ReasoningModeCode::OFF, high, None),
            "reasoning.effort",
        ),
        (
            params(ReasoningModeCode::BUDGET, None, None),
            "reasoning.budget_tokens",
        ),
        (
            params(ReasoningModeCode::DEFAULT, None, Some(1)),
            "reasoning.budget_tokens",
        ),
        (
            params(ReasoningModeCode::EFFORT, high, Some(1)),
            "reasoning.budget_tokens",
        ),
    ];
    for (params, field) in cases {
        rejects(&params, field, Malformed);
        rejects(
            &AddProfile {
                params,
                ..add_profile()
            },
            field,
            Malformed,
        );
        rejects(
            &UpdateProfile {
                params: Some(params),
                ..update_profile()
            },
            field,
            Malformed,
        );
    }
    rejects(
        &params(ReasoningModeCode::BUDGET, None, Some(0)),
        "reasoning.budget_tokens",
        OutOfRange,
    );
}

fn list_models() -> ListModels {
    ListModels {
        provider_kind: ProviderKindCode::OPENROUTER,
        query: None,
        require: Vec::new(),
        refresh: RefreshCatalog::CACHED,
        after: None,
        limit: 1,
    }
}

#[test]
fn list_models_rejects_values_past_their_bounds() {
    list_models().validate().expect("minimal request");
    ListModels {
        limit: MAX_MODEL_PAGE,
        ..list_models()
    }
    .validate()
    .expect("largest page");
    for limit in [0, MAX_MODEL_PAGE + 1] {
        rejects(
            &ListModels {
                limit,
                ..list_models()
            },
            "limit",
            OutOfRange,
        );
    }
    rejects(
        &ListModels {
            query: Some(String::new()),
            ..list_models()
        },
        "query",
        TooShort,
    );
    rejects(
        &ListModels {
            query: Some(s(MAX_MODEL_QUERY + 1)),
            ..list_models()
        },
        "query",
        TooLong,
    );
    rejects(
        &ListModels {
            require: vec![ModelParamCode::TOOLS; MAX_REQUIRED_PARAMS + 1],
            ..list_models()
        },
        "require",
        TooMany,
    );
    rejects(
        &ListModels {
            after: Some(PageToken::new(WireBytes::new(vec![0; MAX_PAGE_TOKEN + 1]))),
            ..list_models()
        },
        "page_token",
        TooLong,
    );
}

fn page_with(model: ModelInfoW) -> ModelPage {
    ModelPage {
        models: vec![model],
        ..model_page()
    }
}

fn price(kind: PriceKind, pico_usd: u64) -> PriceW {
    PriceW { kind, pico_usd }
}

#[test]
fn model_page_rejects_values_past_their_bounds() {
    rejects(
        &ModelPage {
            models: vec![model_info(); usize::from(MAX_MODEL_PAGE) + 1],
            ..model_page()
        },
        "models",
        TooMany,
    );
    rejects(
        &ModelPage {
            ext: ext_over(MAX_EXT_ENTRIES + 1, 0),
            ..model_page()
        },
        "ext",
        TooMany,
    );
    let base = model_info;
    let cases = [
        (
            ModelInfoW {
                id: String::new(),
                ..base()
            },
            "models.id",
            TooShort,
        ),
        (
            ModelInfoW {
                id: s(MAX_MODEL_ID + 1),
                ..base()
            },
            "models.id",
            TooLong,
        ),
        (
            ModelInfoW {
                name: s(MAX_MODEL_ID + 1),
                ..base()
            },
            "models.name",
            TooLong,
        ),
        (
            ModelInfoW {
                prompt_pico_usd: price(PriceKind::FIXED, 0),
                ..base()
            },
            "models.prompt_pico_usd",
            Malformed,
        ),
        (
            ModelInfoW {
                completion_pico_usd: price(PriceKind::FREE, 1),
                ..base()
            },
            "models.completion_pico_usd",
            Malformed,
        ),
        (
            ModelInfoW {
                request_pico_usd: Some(price(PriceKind::DYNAMIC, 1)),
                ..base()
            },
            "models.request_pico_usd",
            Malformed,
        ),
        (
            ModelInfoW {
                params: vec![ModelParamCode::TOOLS; MAX_MODEL_PARAMS + 1],
                ..base()
            },
            "models.params",
            TooMany,
        ),
        (
            ModelInfoW {
                reasoning: Some(ReasoningSupportW {
                    mandatory: ReasoningRequirement::OPTIONAL,
                    efforts: vec![ReasoningLevel::LOW; MAX_MODEL_EFFORTS + 1],
                    budget: ReasoningBudgetSupport::SUPPORTED,
                }),
                ..base()
            },
            "models.reasoning.efforts",
            TooMany,
        ),
        (
            ModelInfoW {
                input: vec![ModalityCode::TEXT; MAX_MODEL_MODALITIES + 1],
                ..base()
            },
            "models.input",
            TooMany,
        ),
        (
            ModelInfoW {
                expires_on: Some("2026-1-01".to_owned()),
                ..base()
            },
            "models.expires_on",
            TooShort,
        ),
        (
            ModelInfoW {
                expires_on: Some("2026/01/01".to_owned()),
                ..base()
            },
            "models.expires_on",
            Malformed,
        ),
        (
            ModelInfoW {
                expires_on: Some("2026-01-0x".to_owned()),
                ..base()
            },
            "models.expires_on",
            Malformed,
        ),
        (
            ModelInfoW {
                ext: ext_over(MAX_MODEL_EXT_ENTRIES + 1, 0),
                ..base()
            },
            "models.ext",
            TooMany,
        ),
        (
            ModelInfoW {
                ext: ext_over(1, MAX_MODEL_EXT_BYTES + 1),
                ..base()
            },
            "models.ext",
            TooLong,
        ),
    ];
    for (model, field, reason) in cases {
        rejects(&page_with(model), field, reason);
    }
    let kept = ModelInfoW {
        prompt_pico_usd: price(PriceKind::new(99), 7),
        completion_pico_usd: price(PriceKind::DYNAMIC, 0),
        cache_read_pico_usd: Some(price(PriceKind::FREE, 0)),
        ..base()
    };
    page_with(kept)
        .validate()
        .expect("valid and unknown prices");
}

#[test]
fn local_models_requires_bounded_positive_rows_only_when_listed() {
    let response = local_models();
    response.validate().expect("maximal local model response");
    LocalModels {
        status: LocalModelListStatus::UNAVAILABLE,
        models: Vec::new(),
        ..response.clone()
    }
    .validate()
    .expect("non-listed status without rows");
    LocalModels {
        status: LocalModelListStatus::new(u16::MAX),
        models: Vec::new(),
        ..response.clone()
    }
    .validate()
    .expect("unknown open status without rows");

    rejects(
        &LocalModels {
            profile_revision: 0,
            ..response.clone()
        },
        "profile_revision",
        OutOfRange,
    );
    rejects(
        &LocalModels {
            configured_model: s(MAX_MODEL_ID + 1),
            ..response.clone()
        },
        "configured_model",
        TooLong,
    );
    rejects(
        &LocalModels {
            models: vec![LocalModelW {
                id: s(MAX_MODEL_ID + 1),
                context_window_tokens: None,
            }],
            ..response.clone()
        },
        "models.id",
        TooLong,
    );
    rejects(
        &LocalModels {
            models: vec![LocalModelW {
                id: s(1),
                context_window_tokens: Some(0),
            }],
            ..response.clone()
        },
        "models.context_window_tokens",
        OutOfRange,
    );
    rejects(
        &LocalModels {
            models: vec![LocalModelW {
                id: s(1),
                context_window_tokens: None,
            }],
            ..LocalModels {
                status: LocalModelListStatus::AUTHENTICATION_FAILED,
                models: Vec::new(),
                ..response.clone()
            }
        },
        "models",
        Malformed,
    );
    rejects(
        &LocalModels {
            models: vec![
                LocalModelW {
                    id: s(1),
                    context_window_tokens: None,
                };
                usize::from(MAX_MODEL_PAGE) + 1
            ],
            ..response
        },
        "models",
        TooMany,
    );
}

#[test]
fn unsaved_local_probe_obeys_profile_url_secret_and_model_bounds() {
    let request = ProbeLocalModels {
        base_url: s(512),
        secret: Some(WriteOnlySecret::new(vec![0xFF; MAX_SECRET])),
    };
    request.validate().expect("maximum request bounds");
    let debug = format!("{request:?}");
    assert!(!debug.contains(&request.base_url));
    assert!(!debug.contains("FF"));
    rejects(
        &ProbeLocalModels {
            base_url: s(513),
            secret: None,
        },
        "base_url",
        TooLong,
    );

    let response = ProbedLocalModels {
        status: LocalModelListStatus::LISTED,
        models: vec![
            LocalModelW {
                id: s(MAX_MODEL_ID),
                context_window_tokens: Some(u32::MAX)
            };
            usize::from(MAX_MODEL_PAGE)
        ],
    };
    response.validate().expect("maximal probe result");
    rejects(
        &ProbedLocalModels {
            models: vec![
                LocalModelW {
                    id: s(1),
                    context_window_tokens: None
                };
                usize::from(MAX_MODEL_PAGE) + 1
            ],
            ..response.clone()
        },
        "models",
        TooMany,
    );
    rejects(
        &ProbedLocalModels {
            status: LocalModelListStatus::UNAVAILABLE,
            models: vec![LocalModelW {
                id: s(1),
                context_window_tokens: None,
            }],
        },
        "models",
        Malformed,
    );
}

#[test]
fn new_codes_name_their_values() {
    assert_eq!(ProviderKindCode::OPENROUTER.to_string(), "openrouter");
    assert_eq!(ReasoningLevel::XHIGH.to_string(), "xhigh");
    assert_eq!(ReasoningLevel::MAX.get(), 6);
    assert_eq!(FailureClass::PROVIDER_BILLING.get(), 16);
    assert_eq!(FailureClass::PROVIDER_MODEL_UNAVAILABLE.get(), 17);
    assert_eq!(UnavailableWhat::MODEL_CATALOG.get(), 4);
    assert_eq!(QuantizationCode::UNKNOWN.to_string(), "unknown");
    assert_eq!(ProviderKindCode::new(9).to_string(), "unknown (9)");
}

#[test]
fn a_context_window_needs_both_tokens_and_source() {
    let decode = |window: &str| {
        serde_json::from_str::<ProfileParamsW>(&format!(
            r#"{{"context_window":{window},"max_output_tokens":null,"temperature_milli":null,
                "reasoning":{{"mode":1,"effort":null,"budget_tokens":null,"visibility":1}}}}"#
        ))
    };
    let whole = decode(r#"{"tokens":8192,"source":3}"#).expect("a whole window");
    assert_eq!(
        whole.context_window,
        Some(ContextWindowW {
            tokens: 8_192,
            source: WindowSourceCode::SERVER,
        })
    );
    assert_eq!(decode("null").expect("no window").context_window, None);
    decode(r#"{"tokens":8192}"#).expect_err("tokens without source");
    decode(r#"{"source":1}"#).expect_err("source without tokens");
}

#[test]
fn only_a_queued_turn_says_how_many_are_ahead() {
    let progress = |phase, ahead| hn_code_protocol::TurnProgress {
        turn_id: hn_code_protocol::re_exports::TurnId::from_bytes([1; 16]),
        phase,
        round: 1,
        ahead,
    };
    progress(hn_code_protocol::TurnPhase::QUEUED_FOR_MODEL, Some(0))
        .validate()
        .expect("queued");
    progress(hn_code_protocol::TurnPhase::STREAMING, None)
        .validate()
        .expect("streaming");
    rejects(
        &progress(hn_code_protocol::TurnPhase::QUEUED_FOR_MODEL, None),
        "ahead",
        Malformed,
    );
    rejects(
        &progress(hn_code_protocol::TurnPhase::STREAMING, Some(1)),
        "ahead",
        Malformed,
    );
    let summary = hn_code_protocol::SummaryProgress {
        summary_id: hn_code_protocol::re_exports::SummaryId::from_bytes([1; 16]),
        phase: hn_code_protocol::TurnPhase::QUEUED_FOR_MODEL,
        ahead: None,
    };
    rejects(&summary, "ahead", Malformed);
}
