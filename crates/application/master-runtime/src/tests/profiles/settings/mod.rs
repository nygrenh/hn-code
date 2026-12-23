//! Provider settings through add, update and idempotent replay.
use crate::prelude::*;

use catalog::{
    ContextWindow, ContextWindowTokens, DataCollection, FallbackModels, ModelName, ModelProfile,
    OpenRouterSettings, ProfileName, ProfileParams, ProviderRouting, ProviderRoutingParts,
    ProviderSettings, ProviderSlug, ReasoningBudgetTokens, ReasoningConfig, ReasoningEffort,
    ReasoningVisibility, WindowSource,
};

use crate::{
    AddProfile, UpdateProfile,
    tests::fixtures::{Env, add_profile, device, key, profile_command, shutdown},
};

fn openrouter(order: &[&str]) -> ProviderSettings {
    let routing = ProviderRouting::new(ProviderRoutingParts {
        order: order
            .iter()
            .map(|slug| ProviderSlug::try_from(*slug).expect("slug"))
            .collect(),
        data_collection: DataCollection::Deny,
        ..ProviderRoutingParts::default()
    })
    .expect("routing");
    let fallbacks = vec![ModelName::try_from("vendor/fallback").expect("model")];
    OpenRouterSettings::new(
        FallbackModels::try_from(fallbacks).expect("fallbacks"),
        routing,
    )
    .into()
}

fn openrouter_command(name: &str, order: &[&str]) -> AddProfile {
    AddProfile {
        provider: openrouter(order),
        params: ProfileParams {
            reasoning: ReasoningConfig::Effort(ReasoningEffort::XHigh),
            reasoning_visibility: ReasoningVisibility::Hidden,
            ..ProfileParams::default()
        },
        ..profile_command(name, None)
    }
}

fn update_command(profile: &ModelProfile, provider: Option<ProviderSettings>) -> UpdateProfile {
    UpdateProfile {
        profile_id: profile.parts().profile_id,
        expected_revision: profile.parts().revision,
        name: None,
        model: None,
        base_url: None,
        params: None,
        provider,
    }
}

fn is_idempotency_conflict(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::IdempotencyConflict
        }
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn openrouter_settings_are_added_updated_and_replayed() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let added_key = key();
    let added = runtime
        .add_profile(
            openrouter_command("routed", &["anthropic"]),
            device(),
            added_key,
        )
        .await
        .expect("add")
        .value;
    assert_eq!(added.parts().provider, openrouter(&["anthropic"]));
    assert_eq!(
        added.parts().params.reasoning,
        ReasoningConfig::Effort(ReasoningEffort::XHigh)
    );
    let replayed = runtime
        .add_profile(
            openrouter_command("routed", &["anthropic"]),
            device(),
            added_key,
        )
        .await
        .expect("replay");
    assert!(replayed.replayed);
    assert_eq!(replayed.value.parts().profile_id, added.parts().profile_id);
    let conflict = runtime
        .add_profile(
            openrouter_command("routed", &["openai"]),
            device(),
            added_key,
        )
        .await
        .expect_err("same key, other routing");
    assert!(is_idempotency_conflict(&conflict), "{conflict:?}");

    let update_key = key();
    let command = update_command(&added, Some(openrouter(&["openai", "google"])));
    let updated = runtime
        .update_profile(command.clone(), device(), update_key)
        .await
        .expect("update");
    assert!(!updated.replayed);
    assert_eq!(
        updated.value.parts().provider,
        openrouter(&["openai", "google"])
    );
    assert!(updated.value.parts().revision > added.parts().revision);
    let again = runtime
        .update_profile(command, device(), update_key)
        .await
        .expect("replay update");
    assert!(again.replayed);
    let other = runtime
        .update_profile(
            update_command(&added, Some(openrouter(&["mistral"]))),
            device(),
            update_key,
        )
        .await
        .expect_err("same key, other routing");
    assert!(is_idempotency_conflict(&other), "{other:?}");
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn profile_updates_refuse_kind_changes_stale_revisions_and_kind_rules() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let profile = add_profile(&runtime, "plain", None).await;
    let error = runtime
        .update_profile(
            update_command(&profile, Some(openrouter(&["anthropic"]))),
            device(),
            key(),
        )
        .await
        .expect_err("kind change");
    assert!(
        matches!(
            error.kind(),
            ErrorKind::Catalog {
                kind: catalog::ErrorKind::Invalid {
                    field: "provider_kind"
                }
            }
        ),
        "{error:?}"
    );
    let renamed = runtime
        .update_profile(
            UpdateProfile {
                name: Some(ProfileName::try_from("renamed").expect("name")),
                ..update_command(&profile, None)
            },
            device(),
            key(),
        )
        .await
        .expect("rename")
        .value;
    assert_eq!(renamed.parts().name.as_str(), "renamed");
    let stale = runtime
        .update_profile(update_command(&profile, None), device(), key())
        .await
        .expect_err("stale revision");
    assert!(
        matches!(
            stale.kind(),
            ErrorKind::Catalog {
                kind: catalog::ErrorKind::Conflict {
                    field: "revision",
                    ..
                }
            }
        ),
        "{stale:?}"
    );
    let hidden = runtime
        .update_profile(
            UpdateProfile {
                params: Some(ProfileParams {
                    reasoning_visibility: ReasoningVisibility::Hidden,
                    ..ProfileParams::default()
                }),
                ..update_command(&renamed, None)
            },
            device(),
            key(),
        )
        .await
        .expect_err("hidden reasoning on openai");
    assert!(
        matches!(
            hidden.kind(),
            ErrorKind::Catalog {
                kind: catalog::ErrorKind::Invalid { field: "reasoning" }
            }
        ),
        "{hidden:?}"
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn profile_adds_refuse_kind_rules_as_invalid() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let budget = ProfileParams {
        reasoning: ReasoningConfig::Budget(
            ReasoningBudgetTokens::try_from(1_024_u32).expect("budget"),
        ),
        ..ProfileParams::default()
    };
    let hidden = ProfileParams {
        reasoning_visibility: ReasoningVisibility::Hidden,
        ..ProfileParams::default()
    };
    let cases = [
        (
            AddProfile {
                model: ModelName::try_from("vendor/fallback").expect("model"),
                ..openrouter_command("fallback", &["anthropic"])
            },
            "fallback_models",
        ),
        (
            AddProfile {
                params: hidden,
                ..profile_command("hidden", Some("sk-test-secret"))
            },
            "reasoning",
        ),
        (
            AddProfile {
                params: budget,
                ..profile_command("budget", None)
            },
            "reasoning",
        ),
    ];
    let retried = key();
    for (command, field) in cases {
        let error = runtime
            .add_profile(command, device(), retried)
            .await
            .expect_err("kind rule");
        assert!(
            matches!(
                error.kind(),
                ErrorKind::Catalog {
                    kind: catalog::ErrorKind::Invalid { field: got }
                } if got == field
            ),
            "{field}: {error:?}"
        );
    }
    let limit = catalog::PageLimit::try_from(8_u16).expect("limit");
    assert!(runtime.list_profiles(limit).await.expect("list").is_empty());
    runtime
        .add_profile(profile_command("valid", None), device(), retried)
        .await
        .expect("a refused add leaves the key unused");
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reused_key_with_another_window_source_conflicts() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let command = |source| AddProfile {
        params: ProfileParams {
            context_window: Some(ContextWindow {
                tokens: ContextWindowTokens::try_from(8_192_u32).expect("tokens"),
                source,
            }),
            ..ProfileParams::default()
        },
        ..profile_command("windowed", None)
    };
    let used = key();
    runtime
        .add_profile(command(WindowSource::Server), device(), used)
        .await
        .expect("add");
    let conflict = runtime
        .add_profile(command(WindowSource::User), device(), used)
        .await
        .expect_err("same key, other source");
    assert!(is_idempotency_conflict(&conflict), "{conflict:?}");
    shutdown(runtime).await;
}
