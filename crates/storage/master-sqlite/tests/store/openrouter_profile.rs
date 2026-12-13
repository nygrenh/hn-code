//! OpenRouter profiles: settings rows round-trip, are replaced, cascade and validate.
use catalog::{
    Actor, AddProfile, CatalogEntity, DataCollection, ErrorKind, FallbackModels, FallbackPolicy,
    LatencyMillis, MasterStore, MaxPrice, ModelName, ModelProfile, OpenRouterSettings,
    ParameterPolicy, ProfileName, ProfileParams, ProviderRouting, ProviderRoutingParts,
    ProviderSettings, ProviderSlug, Quantization, ReasoningBudgetTokens, ReasoningConfig,
    ReasoningEffort, ReasoningVisibility, RemoveProfile, RetentionPolicy, Revision, RoutingSort,
    SecretState, SortBy, SortPartition, TokensPerSecond, UpdateProfile,
};
use id_base::ProfileId;
use money_base::PicoUsd;

use crate::support::{Fixture, at, kind_of, limit};

const SQLITE_CONSTRAINT_FOREIGNKEY: &str = "787";

fn slugs(names: &[&str]) -> Vec<ProviderSlug> {
    names
        .iter()
        .map(|name| ProviderSlug::try_from(*name).expect("slug"))
        .collect()
}

fn models(names: &[&str]) -> FallbackModels {
    let models: Vec<_> = names
        .iter()
        .map(|name| ModelName::try_from(*name).expect("model"))
        .collect();
    FallbackModels::try_from(models).expect("fallbacks")
}

fn full_settings() -> ProviderSettings {
    let routing = ProviderRouting::new(ProviderRoutingParts {
        order: slugs(&["anthropic", "deepinfra/turbo"]),
        only: slugs(&["anthropic", "openai", "deepinfra/turbo"]),
        ignore: slugs(&["together"]),
        allow_fallbacks: FallbackPolicy::Deny,
        require_parameters: ParameterPolicy::Require,
        data_collection: DataCollection::Deny,
        zdr: RetentionPolicy::ZeroRetentionOnly,
        quantizations: vec![Quantization::Fp8, Quantization::Bf16],
        sort: Some(RoutingSort {
            by: SortBy::Throughput,
            partition: SortPartition::None,
        }),
        max_price: Some(
            MaxPrice::new(Some(PicoUsd::from_pico(3_000_000)), None).expect("max price"),
        ),
        preferred_min_throughput: Some(TokensPerSecond::try_from(50_u32).expect("throughput")),
        preferred_max_latency: Some(LatencyMillis::try_from(2_000_u32).expect("latency")),
    })
    .expect("routing");
    OpenRouterSettings::new(models(&["openai/gpt-5", "google/gemini-3"]), routing).into()
}

fn profile_id(n: u8) -> ProfileId {
    ProfileId::from_bytes([n; 16])
}

fn add(n: u8, provider: ProviderSettings) -> AddProfile {
    AddProfile {
        profile_id: profile_id(n),
        name: ProfileName::try_from(format!("router {n}")).expect("name"),
        provider,
        model: ModelName::try_from("anthropic/claude").expect("model"),
        base_url: None,
        params: ProfileParams {
            reasoning: ReasoningConfig::Budget(
                ReasoningBudgetTokens::try_from(4_096_u32).expect("budget"),
            ),
            reasoning_visibility: ReasoningVisibility::Hidden,
            ..ProfileParams::default()
        },
        secret: SecretState::None,
        by: Actor::Master,
        at: at(0),
    }
}

fn update(n: u8, revision: i64, provider: Option<ProviderSettings>) -> UpdateProfile {
    UpdateProfile {
        profile_id: profile_id(n),
        expected_revision: Revision::try_from(revision).expect("revision"),
        name: None,
        model: None,
        base_url: None,
        params: None,
        provider,
        by: Actor::Master,
        at: at(30),
    }
}

fn is_corrupt(kind: &ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::Corrupt {
            entity: CatalogEntity::Profile,
            ..
        }
    )
}

async fn added(fixture: &Fixture, n: u8) -> ModelProfile {
    fixture
        .store
        .add_profile(add(n, full_settings()), fixture.write())
        .await
        .expect("add")
}

async fn settings_rows(fixture: &Fixture) -> i64 {
    let raw = fixture.raw().await;
    sqlx::query_scalar!(
        r#"SELECT (SELECT COUNT(*) FROM openrouter_profiles)
             + (SELECT COUNT(*) FROM openrouter_profile_slugs)
             + (SELECT COUNT(*) FROM openrouter_profile_quantizations)
             + (SELECT COUNT(*) FROM openrouter_fallback_models) AS "rows!: i64""#
    )
    .fetch_one(raw.pool())
    .await
    .expect("count")
}

#[tokio::test]
async fn full_settings_round_trip_through_add_get_and_list() {
    let fixture = Fixture::new().await;
    let stored = added(&fixture, 1).await;
    assert_eq!(stored.parts().provider, full_settings());
    assert_eq!(stored.parts().params, add(1, full_settings()).params);
    assert_eq!(
        fixture.store.get_profile(profile_id(1)).await.expect("get"),
        stored
    );
    let listed = fixture.store.list_profiles(limit(8)).await.expect("list");
    assert_eq!(listed.first().expect("listing").profile, stored);

    let default = fixture
        .store
        .add_profile(
            add(2, OpenRouterSettings::default().into()),
            fixture.write(),
        )
        .await
        .expect("add defaults");
    assert_eq!(
        default.parts().provider,
        ProviderSettings::OpenRouter(OpenRouterSettings::default())
    );
}

#[tokio::test]
async fn update_replaces_lists_and_keeps_settings_when_absent() {
    let fixture = Fixture::new().await;
    added(&fixture, 1).await;
    let routing = ProviderRouting::new(ProviderRoutingParts {
        order: slugs(&["openai"]),
        ..ProviderRoutingParts::default()
    })
    .expect("routing");
    let smaller: ProviderSettings =
        OpenRouterSettings::new(models(&["meta/llama"]), routing).into();
    let updated = fixture
        .store
        .update_profile(update(1, 1, Some(smaller.clone())), fixture.write())
        .await
        .expect("update");
    assert_eq!(updated.parts().provider, smaller);
    assert_eq!(updated.parts().revision.get(), 2);
    assert_eq!(
        fixture.store.get_profile(profile_id(1)).await.expect("get"),
        updated
    );
    assert_eq!(settings_rows(&fixture).await, 3);

    let renamed = fixture
        .store
        .update_profile(update(1, 2, None), fixture.write())
        .await
        .expect("update without provider");
    assert_eq!(renamed.parts().provider, smaller);
}

#[tokio::test]
async fn update_refuses_a_kind_change_and_a_primary_fallback() {
    let fixture = Fixture::new().await;
    added(&fixture, 1).await;
    assert_eq!(
        kind_of(
            fixture
                .store
                .update_profile(
                    update(1, 1, Some(ProviderSettings::OpenAi)),
                    fixture.write()
                )
                .await
        ),
        ErrorKind::Invalid {
            field: "provider_kind"
        }
    );
    let primary =
        OpenRouterSettings::new(models(&["anthropic/claude"]), ProviderRouting::default());
    assert_eq!(
        kind_of(
            fixture
                .store
                .update_profile(update(1, 1, Some(primary.into())), fixture.write())
                .await
        ),
        ErrorKind::Invalid {
            field: "fallback_models"
        }
    );
    let unchanged = fixture.store.get_profile(profile_id(1)).await.expect("get");
    assert_eq!(unchanged.parts().provider, full_settings());
    assert_eq!(unchanged.parts().revision.get(), 1);
}

#[tokio::test]
async fn a_max_price_beyond_the_column_range_is_invalid_and_stores_nothing() {
    let fixture = Fixture::new().await;
    let routing = ProviderRouting::new(ProviderRoutingParts {
        max_price: Some(
            MaxPrice::new(None, Some(PicoUsd::from_pico(u64::MAX))).expect("max price"),
        ),
        ..ProviderRoutingParts::default()
    })
    .expect("routing");
    let provider = OpenRouterSettings::new(FallbackModels::default(), routing).into();
    assert_eq!(
        kind_of(
            fixture
                .store
                .add_profile(add(1, provider), fixture.write())
                .await
        ),
        ErrorKind::Invalid { field: "max_price" }
    );
    assert!(
        fixture
            .store
            .list_profiles(limit(8))
            .await
            .expect("list")
            .is_empty()
    );
}

#[tokio::test]
async fn add_rejects_kind_rule_violations_as_invalid_and_stores_nothing() {
    let fixture = Fixture::new().await;
    let primary_fallback: ProviderSettings =
        OpenRouterSettings::new(models(&["anthropic/claude"]), ProviderRouting::default()).into();
    let hidden = ProfileParams {
        reasoning_visibility: ReasoningVisibility::Hidden,
        ..ProfileParams::default()
    };
    let budget = ProfileParams {
        reasoning_visibility: ReasoningVisibility::Shown,
        ..add(1, ProviderSettings::OpenAi).params
    };
    let cases = [
        (
            primary_fallback,
            add(1, full_settings()).params,
            "fallback_models",
        ),
        (ProviderSettings::OpenAi, hidden, "reasoning"),
        (ProviderSettings::OpenAi, budget, "reasoning"),
    ];
    for (provider, params, field) in cases {
        let mut command = add(1, provider);
        command.params = params;
        assert_eq!(
            kind_of(fixture.store.add_profile(command, fixture.write()).await),
            ErrorKind::Invalid { field },
            "{field}"
        );
    }
    assert!(
        fixture
            .store
            .list_profiles(limit(8))
            .await
            .expect("list")
            .is_empty()
    );
    added(&fixture, 1).await;
}

#[tokio::test]
async fn compatible_profile_extended_efforts_round_trip() {
    let fixture = Fixture::new().await;
    for (n, effort) in [(1, ReasoningEffort::XHigh), (2, ReasoningEffort::Max)] {
        let mut command = add(n, ProviderSettings::OpenAi);
        command.params = ProfileParams {
            reasoning: ReasoningConfig::Effort(effort),
            ..ProfileParams::default()
        };
        let stored = fixture
            .store
            .add_profile(command, fixture.write())
            .await
            .expect("add");
        let loaded = fixture.store.get_profile(profile_id(n)).await.expect("get");
        assert_eq!(loaded, stored);
        assert_eq!(
            loaded.parts().params.reasoning,
            ReasoningConfig::Effort(effort)
        );
    }
}

#[tokio::test]
async fn removal_cascades_to_every_settings_row() {
    let fixture = Fixture::new().await;
    added(&fixture, 1).await;
    assert!(settings_rows(&fixture).await > 0);
    fixture
        .store
        .remove_profile(
            RemoveProfile {
                profile_id: profile_id(1),
                by: Actor::Master,
                at: at(20),
            },
            fixture.write(),
        )
        .await
        .expect("remove");
    assert_eq!(settings_rows(&fixture).await, 0);
}

#[tokio::test]
async fn an_openrouter_profile_without_its_settings_row_is_corrupt() {
    let fixture = Fixture::new().await;
    added(&fixture, 1).await;
    let raw = fixture.raw().await;
    sqlx::query!("DELETE FROM openrouter_profiles")
        .execute(raw.pool())
        .await
        .expect("tamper");
    let kind = kind_of(fixture.store.get_profile(profile_id(1)).await);
    assert_eq!(
        kind,
        ErrorKind::Corrupt {
            entity: CatalogEntity::Profile,
            detail: "openrouter_settings"
        }
    );
    assert!(is_corrupt(&kind_of(
        fixture.store.list_profiles(limit(8)).await
    )));
}

#[tokio::test]
async fn the_schema_ties_settings_rows_to_the_openrouter_kind() {
    let fixture = Fixture::new().await;
    added(&fixture, 1).await;
    let mut openai = add(2, ProviderSettings::OpenAi);
    openai.params = ProfileParams::default();
    fixture
        .store
        .add_profile(openai, fixture.write())
        .await
        .expect("add openai");
    let raw = fixture.raw().await;
    let openai_id = profile_id(2);
    let openai_arg = openai_id.as_bytes().as_slice();
    let foreign = sqlx::query!(
        "INSERT INTO openrouter_profiles (profile_id, allow_fallbacks, require_parameters,
            data_collection, zdr) VALUES (?1, 'default', 'default', 'default', 'default')",
        openai_arg,
    )
    .execute(raw.pool())
    .await;
    assert_foreign_key(foreign, "settings for an openai profile");
    let router_id = profile_id(1);
    let router_arg = router_id.as_bytes().as_slice();
    let flipped = sqlx::query!(
        "UPDATE model_profiles SET provider_kind = 'openai' WHERE profile_id = ?1",
        router_arg,
    )
    .execute(raw.pool())
    .await;
    assert_foreign_key(flipped, "kind change under settings");
}

#[tokio::test]
async fn stored_values_the_domain_rejects_are_corrupt() {
    let fixture = Fixture::new().await;
    added(&fixture, 1).await;
    let raw = fixture.raw().await;
    // `anthropic` is in `only`; listing it in `ignore` too breaks the routing rule.
    sqlx::query!("UPDATE openrouter_profile_slugs SET slug = 'anthropic' WHERE list = 'ignore'")
        .execute(raw.pool())
        .await
        .expect("tamper ignore");
    assert!(is_corrupt(&kind_of(
        fixture.store.get_profile(profile_id(1)).await
    )));
    sqlx::query!("UPDATE openrouter_profile_slugs SET slug = 'together' WHERE list = 'ignore'")
        .execute(raw.pool())
        .await
        .expect("restore");
    fixture
        .store
        .get_profile(profile_id(1))
        .await
        .expect("valid again");

    sqlx::query!(
        "UPDATE openrouter_fallback_models SET model = 'anthropic/claude' WHERE position = 0"
    )
    .execute(raw.pool())
    .await
    .expect("tamper fallback");
    assert!(is_corrupt(&kind_of(
        fixture.store.get_profile(profile_id(1)).await
    )));
}

#[tokio::test]
async fn a_slug_written_past_the_check_is_corrupt_on_read() {
    let fixture = Fixture::new().await;
    added(&fixture, 1).await;
    let raw = fixture.raw().await;
    let mut conn = raw.pool().acquire().await.expect("connection");
    sqlx::query!("PRAGMA ignore_check_constraints = ON")
        .execute(&mut *conn)
        .await
        .expect("pragma");
    sqlx::query!("UPDATE openrouter_profile_slugs SET slug = 'Bad Slug' WHERE list = 'ignore'")
        .execute(&mut *conn)
        .await
        .expect("tamper");
    assert_eq!(
        kind_of(fixture.store.get_profile(profile_id(1)).await),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Profile,
            detail: "provider_slug"
        }
    );
}

#[tokio::test]
async fn reasoning_an_openai_profile_cannot_use_is_corrupt() {
    let fixture = Fixture::new().await;
    let mut openai = add(1, ProviderSettings::OpenAi);
    openai.params = ProfileParams::default();
    fixture
        .store
        .add_profile(openai, fixture.write())
        .await
        .expect("add");
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE model_profiles SET reasoning_mode = 'budget', reasoning_budget = 64")
        .execute(raw.pool())
        .await
        .expect("tamper");
    let error = fixture
        .store
        .get_profile(profile_id(1))
        .await
        .expect_err("corrupt");
    assert!(is_corrupt(&error.kind()), "{error:?}");
    assert!(
        std::error::Error::source(&error).is_some(),
        "the domain rejection stays the source"
    );
}

#[track_caller]
fn assert_foreign_key<T>(result: Result<T, sqlx::Error>, case: &str) {
    match result {
        Err(sqlx::Error::Database(database)) => assert_eq!(
            database.code().as_deref(),
            Some(SQLITE_CONSTRAINT_FOREIGNKEY),
            "{case}: {}",
            database.message()
        ),
        Err(other) => panic!("{case}: unexpected error {other:?}"),
        Ok(_) => panic!("{case}: the write must be refused"),
    }
}
