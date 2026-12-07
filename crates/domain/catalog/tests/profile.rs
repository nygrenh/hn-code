//! Provider settings, routing bounds and the kind-specific profile rules.
use hn_code_catalog::{
    Actor, ChangeSeq, DataCollection, ErrorKind, FallbackModels, FallbackPolicy,
    MAX_FALLBACK_MODELS, MAX_ROUTING_PROVIDERS, MaxPrice, ModelName, ModelProfile,
    ModelProfileParts, OpenRouterSettings, ProfileName, ProfileParams, ProviderKind,
    ProviderRouting, ProviderRoutingParts, ProviderSettings, ProviderSlug, Quantization,
    ReasoningBudgetTokens, ReasoningConfig, ReasoningEffort, ReasoningVisibility, Revision,
    RoutingSort, SecretState, SortBy, SortPartition, TokensPerSecond, UpdateProfile,
    re_exports::{PicoUsd, ProfileId, Timestamp},
};

fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis).expect("timestamp")
}

fn model(name: &str) -> ModelName {
    ModelName::try_from(name).expect("model")
}

fn slug(name: &str) -> ProviderSlug {
    ProviderSlug::try_from(name).expect("slug")
}

fn slugs(count: usize) -> Vec<ProviderSlug> {
    (0..count).map(|index| slug(&format!("p{index}"))).collect()
}

fn parts(provider: ProviderSettings, params: ProfileParams) -> ModelProfileParts {
    ModelProfileParts {
        profile_id: ProfileId::from_bytes([0xcd; 16]),
        name: ProfileName::try_from("fast").expect("name"),
        provider,
        model: model("anthropic/claude"),
        base_url: None,
        params,
        secret: SecretState::None,
        created_by: Actor::Master,
        created_at: at(1),
        updated_by: Actor::Master,
        updated_at: at(1),
        revision: Revision::MIN,
        change_seq: ChangeSeq::MIN,
    }
}

fn reasoning(config: ReasoningConfig, visibility: ReasoningVisibility) -> ProfileParams {
    ProfileParams {
        reasoning: config,
        reasoning_visibility: visibility,
        ..ProfileParams::default()
    }
}

fn openrouter(fallbacks: &[&str]) -> ProviderSettings {
    let fallbacks = fallbacks.iter().map(|name| model(name)).collect::<Vec<_>>();
    OpenRouterSettings::new(
        FallbackModels::try_from(fallbacks).expect("fallbacks"),
        ProviderRouting::default(),
    )
    .into()
}

fn invalid_field(error: &hn_code_catalog::Error) -> Option<&'static str> {
    match error.kind() {
        ErrorKind::Invalid { field } => Some(field),
        _ => None,
    }
}

fn routing_error(routing: ProviderRoutingParts) -> Option<&'static str> {
    invalid_field(&ProviderRouting::new(routing).expect_err("invalid routing"))
}

fn update(provider: Option<ProviderSettings>) -> UpdateProfile {
    UpdateProfile {
        profile_id: ProfileId::from_bytes([0xcd; 16]),
        expected_revision: Revision::MIN,
        name: None,
        model: None,
        base_url: None,
        params: None,
        provider,
        by: Actor::Master,
        at: at(2),
    }
}

#[test]
fn settings_report_their_kind() {
    assert_eq!(ProviderSettings::OpenAi.kind(), ProviderKind::OpenAi);
    assert!(ProviderSettings::OpenAi.openrouter().is_none());
    let settings = openrouter(&[]);
    assert_eq!(settings.kind(), ProviderKind::OpenRouter);
    assert!(settings.openrouter().is_some());
}

#[test]
fn openai_rejects_reasoning_it_cannot_express() {
    let budget = ReasoningBudgetTokens::try_from(2048_u32).expect("budget");
    for params in [
        reasoning(ReasoningConfig::Budget(budget), ReasoningVisibility::Shown),
        reasoning(ReasoningConfig::Default, ReasoningVisibility::Hidden),
        reasoning(
            ReasoningConfig::Effort(ReasoningEffort::XHigh),
            ReasoningVisibility::Shown,
        ),
        reasoning(
            ReasoningConfig::Effort(ReasoningEffort::Max),
            ReasoningVisibility::Shown,
        ),
    ] {
        let error = ModelProfile::from_parts(parts(ProviderSettings::OpenAi, params))
            .expect_err("unsupported reasoning");
        assert_eq!(invalid_field(&error), Some("reasoning"));
        let message = error.to_string();
        assert_eq!(message, message.to_lowercase());
    }
    for config in [
        ReasoningConfig::Default,
        ReasoningConfig::Off,
        ReasoningConfig::Effort(ReasoningEffort::Minimal),
        ReasoningConfig::Effort(ReasoningEffort::High),
    ] {
        ModelProfile::from_parts(parts(
            ProviderSettings::OpenAi,
            reasoning(config, ReasoningVisibility::Shown),
        ))
        .expect("supported reasoning");
    }
}

#[test]
fn openrouter_accepts_every_reasoning_setting() {
    let budget = ReasoningBudgetTokens::try_from(1024_u32).expect("budget");
    for config in [
        ReasoningConfig::Off,
        ReasoningConfig::Budget(budget),
        ReasoningConfig::Effort(ReasoningEffort::Max),
    ] {
        ModelProfile::from_parts(parts(
            openrouter(&[]),
            reasoning(config, ReasoningVisibility::Hidden),
        ))
        .expect("openrouter reasoning");
    }
}

#[test]
fn fallback_models_are_bounded_unique_and_not_the_primary() {
    let names = (0..=MAX_FALLBACK_MODELS)
        .map(|index| model(&format!("m{index}")))
        .collect::<Vec<_>>();
    let error = FallbackModels::try_from(names.clone()).expect_err("too many");
    assert_eq!(invalid_field(&error), Some("fallback_models"));
    let allowed = FallbackModels::try_from(
        names
            .iter()
            .take(MAX_FALLBACK_MODELS)
            .cloned()
            .collect::<Vec<_>>(),
    )
    .expect("bound");
    assert_eq!(allowed.as_slice().len(), MAX_FALLBACK_MODELS);

    let error = FallbackModels::try_from(vec![model("a"), model("a")]).expect_err("duplicate");
    assert_eq!(invalid_field(&error), Some("fallback_models"));

    let error = ModelProfile::from_parts(parts(
        openrouter(&["openai/gpt", "anthropic/claude"]),
        ProfileParams::default(),
    ))
    .expect_err("fallback is primary");
    assert_eq!(invalid_field(&error), Some("fallback_models"));
    ModelProfile::from_parts(parts(openrouter(&["openai/gpt"]), ProfileParams::default()))
        .expect("distinct fallback");
}

#[test]
fn routing_lists_are_bounded_unique_and_only_excludes_ignore() {
    let over = slugs(MAX_ROUTING_PROVIDERS + 1);
    let cases = [
        (
            ProviderRoutingParts {
                order: over.clone(),
                ..ProviderRoutingParts::default()
            },
            "provider_order",
        ),
        (
            ProviderRoutingParts {
                only: over.clone(),
                ..ProviderRoutingParts::default()
            },
            "provider_only",
        ),
        (
            ProviderRoutingParts {
                ignore: over,
                ..ProviderRoutingParts::default()
            },
            "provider_ignore",
        ),
        (
            ProviderRoutingParts {
                order: vec![slug("a"), slug("a")],
                ..ProviderRoutingParts::default()
            },
            "provider_order",
        ),
        (
            ProviderRoutingParts {
                only: vec![slug("a"), slug("b")],
                ignore: vec![slug("b")],
                ..ProviderRoutingParts::default()
            },
            "provider_ignore",
        ),
        (
            ProviderRoutingParts {
                quantizations: vec![Quantization::Fp8, Quantization::Fp8],
                ..ProviderRoutingParts::default()
            },
            "quantizations",
        ),
    ];
    for (routing, field) in cases {
        assert_eq!(routing_error(routing), Some(field));
    }
}

#[test]
fn full_routing_round_trips_through_its_parts() {
    let routing = ProviderRoutingParts {
        order: slugs(MAX_ROUTING_PROVIDERS),
        only: vec![slug("p0")],
        ignore: vec![slug("x")],
        allow_fallbacks: FallbackPolicy::Deny,
        data_collection: DataCollection::Deny,
        quantizations: Quantization::ALL.to_vec(),
        sort: Some(RoutingSort {
            by: SortBy::Throughput,
            partition: SortPartition::None,
        }),
        max_price: Some(MaxPrice::new(Some(PicoUsd::from_pico(3_000_000)), None).expect("price")),
        preferred_min_throughput: Some(TokensPerSecond::try_from(50_u32).expect("tps")),
        ..ProviderRoutingParts::default()
    };
    let validated = ProviderRouting::new(routing.clone()).expect("routing");
    assert_eq!(validated.parts(), &routing);
    assert_eq!(validated.into_parts(), routing);
}

#[test]
fn max_price_needs_at_least_one_side() {
    let error = MaxPrice::new(None, None).expect_err("empty max price");
    assert_eq!(invalid_field(&error), Some("max_price"));
    let price = MaxPrice::new(None, Some(PicoUsd::ZERO)).expect("completion only");
    assert_eq!(price.prompt(), None);
    assert_eq!(price.completion(), Some(PicoUsd::ZERO));
}

#[test]
fn update_replaces_settings_but_never_the_kind() {
    let current = ModelProfile::from_parts(parts(openrouter(&[]), ProfileParams::default()))
        .expect("profile");
    let error = current
        .clone()
        .apply_update(&update(Some(ProviderSettings::OpenAi)))
        .expect_err("kind change");
    assert_eq!(invalid_field(&error), Some("provider_kind"));

    let replaced = current
        .clone()
        .apply_update(&update(Some(openrouter(&["openai/gpt"]))))
        .expect("same kind");
    assert_eq!(replaced.parts().provider, openrouter(&["openai/gpt"]));

    let kept = current.clone().apply_update(&update(None)).expect("keep");
    assert_eq!(kept, current);
}

#[test]
fn update_revalidates_the_combined_profile() {
    let current =
        ModelProfile::from_parts(parts(openrouter(&["openai/gpt"]), ProfileParams::default()))
            .expect("profile");
    let mut to_fallback = update(None);
    to_fallback.model = Some(model("openai/gpt"));
    let error = current
        .clone()
        .apply_update(&to_fallback)
        .expect_err("primary becomes a fallback");
    assert_eq!(invalid_field(&error), Some("fallback_models"));

    let openai =
        ModelProfile::from_parts(parts(ProviderSettings::OpenAi, ProfileParams::default()))
            .expect("profile");
    let mut hidden = update(None);
    hidden.params = Some(reasoning(ReasoningConfig::Off, ReasoningVisibility::Hidden));
    let error = openai.apply_update(&hidden).expect_err("hidden on openai");
    assert_eq!(invalid_field(&error), Some("reasoning"));
}

const fn assert_send_sync<T: Send + Sync>() {}

const _: () = {
    assert_send_sync::<ProviderSettings>();
    assert_send_sync::<OpenRouterSettings>();
    assert_send_sync::<ProviderRouting>();
};
