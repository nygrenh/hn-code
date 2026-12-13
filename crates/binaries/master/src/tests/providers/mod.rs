//! Profile → adapter settings per provider kind, unusable profiles and the catalogue
//! sources.
use crate::prelude::*;

use agent_openai::ReasoningEffort as OpenAiEffort;
use agent_openrouter::{
    DataCollection, FallbackPolicy, ParameterPolicy, Quantization, Reasoning, ReasoningEffort,
    ReasoningVisibility, RetentionPolicy, RoutingSort, SortBy, SortPartition,
};
use catalog::{
    Actor, BaseUrl, ChangeSeq, DataCollection as ProfileDataCollection, FallbackModels,
    FallbackPolicy as ProfileFallbackPolicy, LatencyMillis, MaxOutputTokens, MaxPrice, ModelName,
    ModelProfile, ModelProfileParts, OpenRouterSettings, ParameterPolicy as ProfileParameterPolicy,
    ProfileName, ProfileParams, ProviderKind, ProviderRouting, ProviderRoutingParts,
    ProviderSettings, ProviderSlug, Quantization as ProfileQuantization, ReasoningBudgetTokens,
    ReasoningConfig, ReasoningEffort as ProfileEffort, ReasoningVisibility as ProfileVisibility,
    RetentionPolicy as ProfileRetention, Revision, RoutingSort as ProfileSort, SecretState,
    SortBy as ProfileSortBy, SortPartition as ProfileSortPartition, TemperatureMilli,
    TokensPerSecond,
    re_exports::{PicoUsd, ProfileId, Timestamp},
};
use master_runtime::ModelProviderFactory;

use crate::providers::{KINDS, Providers, catalogs, openai_config, openrouter_config};

fn profile(
    provider: ProviderSettings,
    base_url: Option<&str>,
    params: ProfileParams,
) -> ModelProfile {
    let at = Timestamp::from_unix_millis(1).unwrap();
    ModelProfile::from_parts(ModelProfileParts {
        profile_id: ProfileId::from_bytes([7; 16]),
        name: ProfileName::try_from("p").unwrap(),
        provider,
        model: ModelName::try_from("anthropic/claude-sonnet-4.5").unwrap(),
        base_url: base_url.map(|url| BaseUrl::try_from(url).unwrap()),
        params,
        secret: SecretState::None,
        created_by: Actor::Master,
        created_at: at,
        updated_by: Actor::Master,
        updated_at: at,
        revision: Revision::MIN,
        change_seq: ChangeSeq::MIN,
    })
    .unwrap()
}

fn slugs(names: &[&str]) -> Vec<ProviderSlug> {
    names
        .iter()
        .map(|name| ProviderSlug::try_from(*name).unwrap())
        .collect()
}

fn openrouter_settings() -> OpenRouterSettings {
    let routing = ProviderRouting::new(ProviderRoutingParts {
        order: slugs(&["anthropic", "deepinfra/turbo"]),
        only: slugs(&["anthropic"]),
        ignore: slugs(&["azure"]),
        allow_fallbacks: ProfileFallbackPolicy::Deny,
        require_parameters: ProfileParameterPolicy::Require,
        data_collection: ProfileDataCollection::Deny,
        zdr: ProfileRetention::ZeroRetentionOnly,
        quantizations: vec![ProfileQuantization::Fp8, ProfileQuantization::Bf16],
        sort: Some(ProfileSort {
            by: ProfileSortBy::Throughput,
            partition: ProfileSortPartition::None,
        }),
        max_price: Some(MaxPrice::new(Some(PicoUsd::from_pico(3_000_000)), None).unwrap()),
        preferred_min_throughput: Some(TokensPerSecond::try_from(50_u32).unwrap()),
        preferred_max_latency: Some(LatencyMillis::try_from(2_000_u32).unwrap()),
    })
    .unwrap();
    let fallbacks = vec![ModelName::try_from("openai/gpt-5").unwrap()];
    OpenRouterSettings::new(FallbackModels::try_from(fallbacks).unwrap(), routing)
}

#[test]
fn every_kind_is_advertised_and_only_openrouter_has_a_catalogue() {
    assert_eq!(KINDS, [ProviderKind::OpenAi, ProviderKind::OpenRouter]);
    let catalogs = catalogs().unwrap();
    assert_eq!(
        catalogs.kinds().collect::<Vec<_>>(),
        [ProviderKind::OpenRouter]
    );
}

#[test]
fn openai_profiles_map_params_and_effort() {
    let params = ProfileParams {
        max_output_tokens: Some(MaxOutputTokens::try_from(512_u32).unwrap()),
        temperature_milli: Some(TemperatureMilli::try_from(700_u16).unwrap()),
        reasoning: ReasoningConfig::Effort(ProfileEffort::Minimal),
        ..ProfileParams::default()
    };
    let profile = profile(ProviderSettings::OpenAi, Some("http://127.0.0.1:9"), params);
    let config = openai_config(&profile, Some("sk-test")).unwrap();
    assert_eq!(config.base_url(), "http://127.0.0.1:9");
    assert_eq!(config.model(), "anthropic/claude-sonnet-4.5");
    assert_eq!(config.max_tokens(), Some(512));
    assert_eq!(config.temperature(), Some(0.7));
    assert_eq!(config.reasoning_effort(), Some(OpenAiEffort::Minimal));
}

#[test]
fn openai_reasoning_off_sends_effort_none() {
    let params = ProfileParams {
        reasoning: ReasoningConfig::Off,
        ..ProfileParams::default()
    };
    let profile = profile(ProviderSettings::OpenAi, None, params);
    let config = openai_config(&profile, None).unwrap();
    assert_eq!(config.reasoning_effort(), Some(OpenAiEffort::None));
}

#[test]
fn openai_maps_xhigh_and_max_efforts() {
    for (profile_effort, expected) in [
        (ProfileEffort::XHigh, OpenAiEffort::XHigh),
        (ProfileEffort::Max, OpenAiEffort::Max),
    ] {
        let params = ProfileParams {
            reasoning: ReasoningConfig::Effort(profile_effort),
            ..ProfileParams::default()
        };
        let profile = profile(ProviderSettings::OpenAi, None, params);
        let config = openai_config(&profile, None).unwrap();
        assert_eq!(config.reasoning_effort(), Some(expected));
    }
}

#[test]
fn openrouter_profiles_map_every_setting() {
    let params = ProfileParams {
        max_output_tokens: Some(MaxOutputTokens::try_from(4096_u32).unwrap()),
        temperature_milli: Some(TemperatureMilli::try_from(1_000_u16).unwrap()),
        reasoning: ReasoningConfig::Budget(ReasoningBudgetTokens::try_from(2048_u32).unwrap()),
        reasoning_visibility: ProfileVisibility::Hidden,
        ..ProfileParams::default()
    };
    let settings = openrouter_settings();
    let profile = profile(
        ProviderSettings::OpenRouter(settings.clone()),
        Some("http://127.0.0.1:9/api/v1"),
        params,
    );
    let config = openrouter_config(&profile, &settings, "sk-or-test").unwrap();
    assert_eq!(config.base_url(), "http://127.0.0.1:9/api/v1");
    assert_eq!(config.model(), "anthropic/claude-sonnet-4.5");
    assert_eq!(config.fallback_models(), ["openai/gpt-5"]);
    assert_eq!(config.max_tokens(), Some(4096));
    assert_eq!(config.temperature(), Some(1.0));
    assert_eq!(
        config.reasoning(),
        Reasoning::Budget(2048.try_into().unwrap())
    );
    assert_eq!(config.reasoning_visibility(), ReasoningVisibility::Hidden);
    let routing = config.routing().parts();
    assert_eq!(routing.order, ["anthropic", "deepinfra/turbo"]);
    assert_eq!(routing.only, ["anthropic"]);
    assert_eq!(routing.ignore, ["azure"]);
    assert_eq!(routing.allow_fallbacks, FallbackPolicy::Deny);
    assert_eq!(routing.require_parameters, ParameterPolicy::Require);
    assert_eq!(routing.data_collection, DataCollection::Deny);
    assert_eq!(routing.zdr, RetentionPolicy::ZeroRetentionOnly);
    assert_eq!(
        routing.quantizations,
        [Quantization::Fp8, Quantization::Bf16]
    );
    assert_eq!(
        routing.sort,
        Some(RoutingSort {
            by: SortBy::Throughput,
            partition: SortPartition::None,
        })
    );
    let max_price = routing.max_price.unwrap();
    assert_eq!(max_price.prompt(), Some(PicoUsd::from_pico(3_000_000)));
    assert_eq!(max_price.completion(), None);
    assert_eq!(routing.preferred_min_throughput, Some(50));
    assert_eq!(routing.preferred_max_latency_ms, Some(2_000));
}

#[test]
fn openrouter_defaults_and_efforts_map() {
    let settings = OpenRouterSettings::new(FallbackModels::default(), ProviderRouting::default());
    for (effort, expected) in [
        (ProfileEffort::Minimal, ReasoningEffort::Minimal),
        (ProfileEffort::XHigh, ReasoningEffort::XHigh),
        (ProfileEffort::Max, ReasoningEffort::Max),
    ] {
        let params = ProfileParams {
            reasoning: ReasoningConfig::Effort(effort),
            ..ProfileParams::default()
        };
        let profile = profile(ProviderSettings::OpenRouter(settings.clone()), None, params);
        let config = openrouter_config(&profile, &settings, "sk-or-test").unwrap();
        assert_eq!(config.base_url(), agent_openrouter::DEFAULT_BASE_URL);
        assert_eq!(config.reasoning(), Reasoning::Effort(expected));
        assert!(config.routing().is_default());
        assert!(config.fallback_models().is_empty());
    }
}

#[test]
fn factory_builds_each_kind_and_refuses_unusable_profiles() {
    let factory = Providers;
    let openai = profile(ProviderSettings::OpenAi, None, ProfileParams::default());
    assert!(factory.build(&openai, None).unwrap().is_some());

    let settings = openrouter_settings();
    let openrouter = profile(
        ProviderSettings::OpenRouter(settings),
        None,
        ProfileParams::default(),
    );
    // An OpenRouter profile without a key cannot authenticate.
    assert!(factory.build(&openrouter, None).unwrap().is_none());

    // The domain accepts a query in the base URL; both adapters refuse it.
    let query = Some("https://example.test/v1?key=1");
    let openai = profile(ProviderSettings::OpenAi, query, ProfileParams::default());
    assert!(factory.build(&openai, None).unwrap().is_none());
    let error = openai_config(&openai, None).unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Config), "{error}");
    let settings = openrouter_settings();
    let openrouter = profile(
        ProviderSettings::OpenRouter(settings.clone()),
        query,
        ProfileParams::default(),
    );
    let error = openrouter_config(&openrouter, &settings, "sk-or-test").unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Config), "{error}");
}
