//! `hn-code profiles` and `hn-code models`: flags to wire settings, JSON shapes, and
//! usage errors caught before the master is contacted.

use protocol::{
    ContextWindowW, DataCollectionCode, FallbackPolicyCode, ModelParamCode, ProviderKindCode,
    QuantizationCode, ReasoningModeCode, ReasoningVisibilityCode, RefreshCatalog, SortByCode,
    SortPartitionCode, WindowSourceCode,
};

use crate::common::Env;
use crate::fake::{FakeMaster, Options, Seen};
use crate::profiles_script::{MODELS, PROFILE, ROUTED, ROUTED_REVISION};

async fn paired() -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

#[tokio::test(flavor = "multi_thread")]
async fn profiles_check_lists_models_and_compares_the_configured_id_exactly() {
    let (env, fake) = paired().await;
    let result = env
        .run(&["--json", "profiles", "check", "default"], "")
        .await;
    let json = result.json();
    assert_eq!(json["profile_id"], PROFILE.to_string());
    assert_eq!(json["profile_revision"], 1);
    assert_eq!(json["configured_model"], "gpt");
    assert_eq!(json["configured_model_available"], false);
    assert_eq!(json["status"], "listed");
    assert_eq!(json["models"][0]["id"], "gpt-latest");
    assert_eq!(json["models"][0]["context_window_tokens"], 262_144);
    assert!(fake.seen().contains(&Seen::ListLocalModels(PROFILE)));

    let text = env.run(&["profiles", "check", "default"], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(text.stdout.contains("gpt: not listed"), "{}", text.stdout);
}

fn added(fake: &FakeMaster) -> Vec<Seen> {
    fake.seen()
        .into_iter()
        .filter(|seen| matches!(seen, Seen::AddProfile { .. }))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn profiles_add_and_ls_print_profiles_without_secrets() {
    let (env, fake) = paired().await;
    let added_json = env
        .run(
            &[
                "--json",
                "profiles",
                "add",
                "default",
                "--provider",
                "openai",
                "--model",
                "gpt",
            ],
            "sk-test-key\n",
        )
        .await
        .json();
    assert_eq!(added_json["profile"]["id"], PROFILE.to_string());
    assert_eq!(added_json["profile"]["has_secret"], true);
    assert_eq!(added_json["profile"]["reasoning"], "default");
    assert!(added_json["profile"]["openrouter"].is_null());
    assert_eq!(fake.secrets(), [b"sk-test-key".to_vec()]);
    let listed = env.run(&["--json", "profiles", "ls"], "").await.json();
    assert_eq!(listed["profiles"][0]["provider_kind"], "openai");
    assert_eq!(listed["profiles"][1]["provider_kind"], "openrouter");
    assert_eq!(
        listed["profiles"][1]["openrouter"]["fallback_models"][0],
        "anthropic/claude"
    );
    assert!(listed["title_profile"].is_null());
    let text = env.run(&["profiles", "ls"], "").await;
    assert!(
        text.stdout
            .contains("routed  OpenRouter/openai/gpt-5  (key set)  fallbacks anthropic/claude"),
        "{text:?}"
    );
    // Provider kinds are closed: an unknown one is a usage error.
    let unknown = env
        .run(
            &[
                "profiles",
                "add",
                "local",
                "--provider",
                "ollama",
                "--model",
                "m",
                "--no-secret",
            ],
            "",
        )
        .await;
    assert_eq!(unknown.code, 2, "{unknown:?}");
    assert_eq!(fake.secrets().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn openrouter_profile_flags_become_wire_settings() {
    let (env, fake) = paired().await;
    let added_json = env
        .run(
            &[
                "--json",
                "profiles",
                "add",
                "routed",
                "--provider",
                "openrouter",
                "--model",
                "openai/gpt-5",
                "--fallback",
                "anthropic/claude",
                "--fallback",
                "google/gemini",
                "--provider-order",
                "openai",
                "--ignore",
                "deepinfra",
                "--no-fallbacks",
                "--require-parameters",
                "--deny-data-collection",
                "--zdr",
                "--quantization",
                "fp8",
                "--sort",
                "throughput",
                "--sort-partition",
                "none",
                "--max-prompt-price",
                "1.25",
                "--max-completion-price",
                "10",
                "--context-window",
                "400000",
                "--reasoning-budget",
                "2048",
                "--hide-reasoning",
                "--no-secret",
            ],
            "",
        )
        .await
        .json();
    let seen = added(&fake);
    let [
        Seen::AddProfile {
            kind,
            params,
            openrouter: Some(settings),
        },
    ] = seen.as_slice()
    else {
        panic!("one OpenRouter AddProfile expected: {:?}", fake.seen());
    };
    assert_eq!(*kind, ProviderKindCode::OPENROUTER);
    assert_eq!(
        params.context_window,
        Some(ContextWindowW {
            tokens: 400_000,
            source: WindowSourceCode::USER
        })
    );
    assert_eq!(params.reasoning.mode, ReasoningModeCode::BUDGET);
    assert_eq!(params.reasoning.budget_tokens, Some(2048));
    assert_eq!(params.reasoning.visibility, ReasoningVisibilityCode::HIDDEN);
    assert_eq!(
        settings.fallback_models,
        ["anthropic/claude", "google/gemini"]
    );
    assert_eq!(settings.order, ["openai"]);
    assert_eq!(settings.ignore, ["deepinfra"]);
    assert_eq!(settings.allow_fallbacks, Some(FallbackPolicyCode::DENY));
    assert_eq!(settings.data_collection, Some(DataCollectionCode::DENY));
    assert_eq!(settings.quantizations, [QuantizationCode::FP8]);
    assert_eq!(settings.sort, Some(SortByCode::THROUGHPUT));
    assert_eq!(settings.sort_partition, Some(SortPartitionCode::NONE));
    // USD per million tokens to pico-USD per token.
    assert_eq!(settings.max_prompt_pico_usd, Some(1_250_000));
    assert_eq!(settings.max_completion_pico_usd, Some(10_000_000));
    let profile = &added_json["profile"];
    assert_eq!(profile["provider_kind"], "openrouter");
    assert_eq!(profile["context_window_tokens"], 400_000);
    assert_eq!(profile["context_window_source"], "user");
    assert_eq!(profile["reasoning"], "budget");
    assert_eq!(profile["reasoning_budget_tokens"], 2048);
    assert_eq!(profile["reasoning_visibility"], "hidden");
    assert_eq!(profile["openrouter"]["zdr"], "zero_retention_only");
    assert_eq!(profile["openrouter"]["max_prompt_usd_per_mtok"], "1.25");
    assert_eq!(profile["openrouter"]["max_completion_usd_per_mtok"], "10");
}

#[tokio::test(flavor = "multi_thread")]
async fn conflicting_profile_flags_fail_before_connecting() {
    let (env, fake) = paired().await;
    let accepted = fake.accepted();
    let base = [
        "--json",
        "profiles",
        "add",
        "p",
        "--model",
        "m",
        "--no-secret",
    ];
    let cases: [&[&str]; 6] = [
        &[
            "--provider",
            "openrouter",
            "--reasoning",
            "high",
            "--reasoning-budget",
            "100",
        ],
        &[
            "--provider",
            "openrouter",
            "--only",
            "openai",
            "--ignore",
            "openai",
        ],
        &["--provider", "openrouter", "--sort-partition", "model"],
        &["--provider", "openai", "--fallback", "x/y"],
        &[
            "--provider",
            "openrouter",
            "--max-prompt-price",
            "0.0000001",
        ],
        &["--provider", "openrouter", "--reasoning-budget", "0"],
    ];
    for case in cases {
        let args: Vec<&str> = base.iter().chain(case).copied().collect();
        let run = env.run(&args, "").await;
        assert_eq!(run.code, 2, "{case:?}: {run:?}");
    }
    assert_eq!(fake.accepted(), accepted, "no connection was made");
    assert!(added(&fake).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn profiles_update_merges_flags_onto_the_current_profile() {
    let (env, fake) = paired().await;
    let routed = ROUTED.to_string();
    let updated = env
        .run(
            &[
                "--json",
                "profiles",
                "update",
                &routed,
                "--model",
                "openai/gpt-5-mini",
                "--only",
                "openai",
                "--reasoning",
                "xhigh",
            ],
            "",
        )
        .await
        .json();
    let update = fake
        .seen()
        .into_iter()
        .find_map(|seen| match seen {
            Seen::UpdateProfile(update) => Some(update),
            _ => None,
        })
        .unwrap();
    assert_eq!(update.profile_id, ROUTED);
    assert_eq!(update.expected_revision, ROUTED_REVISION);
    assert_eq!(update.model.as_deref(), Some("openai/gpt-5-mini"));
    let settings = update.openrouter.as_ref().unwrap();
    // Kept from the current profile, with the new allow-list added.
    assert_eq!(settings.fallback_models, ["anthropic/claude"]);
    assert_eq!(settings.sort, Some(SortByCode::PRICE));
    assert_eq!(settings.only, ["openai"]);
    let params = update.params.as_ref().unwrap();
    assert_eq!(params.reasoning.mode, ReasoningModeCode::EFFORT);
    assert_eq!(updated["profile"]["revision"], ROUTED_REVISION + 1);
    assert_eq!(updated["profile"]["reasoning"], "xhigh");

    let cleared = env
        .run(
            &["--json", "profiles", "update", &routed, "--clear-routing"],
            "",
        )
        .await
        .json();
    assert_eq!(
        cleared["profile"]["openrouter"]["fallback_models"],
        serde_json::json!([])
    );
    assert!(cleared["profile"]["openrouter"]["sort"].is_null());

    let openai = PROFILE.to_string();
    let routing_on_openai = env.run(&["profiles", "update", &openai, "--zdr"], "").await;
    assert_eq!(routing_on_openai.code, 2, "{routing_on_openai:?}");
    let nothing = env.run(&["profiles", "update", &openai], "").await;
    assert_eq!(nothing.code, 2, "{nothing:?}");
    let missing = env
        .run(
            &[
                "profiles",
                "update",
                "00000000-0000-4000-8000-000000000009",
                "--name",
                "x",
            ],
            "",
        )
        .await;
    assert_eq!(missing.code, 2, "{missing:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn models_ls_pages_the_catalogue_and_prints_prices() {
    let (env, fake) = paired().await;
    let listed = env
        .run(
            &[
                "--json",
                "models",
                "ls",
                "--query",
                "gpt",
                "--tools",
                "--refresh",
                "--limit",
                "3",
            ],
            "",
        )
        .await
        .json();
    let ids: Vec<&str> = listed["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|model| model["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, MODELS);
    let first = &listed["models"][0];
    assert_eq!(first["context_length"], 200_000);
    assert_eq!(first["prompt_usd_per_mtok"], "1.25");
    assert_eq!(first["completion_usd_per_mtok"], "10");
    assert_eq!(first["params"], serde_json::json!(["tools", "reasoning"]));
    assert_eq!(listed["total"], 3);
    assert_eq!(listed["freshness"], "fresh");
    let reads: Vec<protocol::ListModels> = fake
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::ListModels(list) => Some(list),
            _ => None,
        })
        .collect();
    assert_eq!(reads.len(), 2, "{reads:?}");
    assert_eq!(reads[0].provider_kind, ProviderKindCode::OPENROUTER);
    assert_eq!(reads[0].query.as_deref(), Some("gpt"));
    assert_eq!(reads[0].require, [ModelParamCode::TOOLS]);
    assert_eq!(reads[0].refresh, RefreshCatalog::REFRESH);
    assert_eq!(reads[0].limit, 3);
    // The second page continues the same snapshot and asks only for the rest.
    assert!(reads[1].after.is_some());
    assert_eq!(reads[1].refresh, RefreshCatalog::CACHED);
    assert_eq!(reads[1].limit, 1);

    let text = env.run(&["models", "ls", "--limit", "1"], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert_eq!(
        text.stdout.trim_end(),
        "openai/gpt-5  200k ctx  in $1.25  out $10.00"
    );
    let too_many = env.run(&["models", "ls", "--limit", "0"], "").await;
    assert_eq!(too_many.code, 2, "{too_many:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn profiles_update_set_key_replaces_the_key_by_name_without_other_changes() {
    let (env, fake) = paired().await;
    let run = env
        .run(
            &["profiles", "update", "routed", "--set-key"],
            "sk-new-key\n",
        )
        .await;
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout
            .starts_with("replaced the API key of profile routed"),
        "{run:?}"
    );
    assert!(!run.stdout.contains("sk-new-key") && !run.stderr.contains("sk-new-key"));
    assert_eq!(fake.secrets(), [b"sk-new-key".to_vec()]);
    let seen = fake.seen();
    assert!(seen.contains(&Seen::SetProfileSecret(ROUTED)), "{seen:?}");
    assert!(
        !seen
            .iter()
            .any(|seen| matches!(seen, Seen::UpdateProfile(_))),
        "a key-only change sends no profile update: {seen:?}"
    );
    let with_field = env
        .run(
            &[
                "--json",
                "profiles",
                "update",
                "routed",
                "--set-key",
                "--model",
                "m",
            ],
            "k2\n",
        )
        .await
        .json();
    assert_eq!(with_field["profile"]["name"], "routed");
    assert_eq!(fake.secrets().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn profiles_update_set_key_refuses_an_empty_key_or_unknown_profile_before_changing_anything()
{
    let (env, fake) = paired().await;
    let empty = env
        .run(&["profiles", "update", "routed", "--set-key"], "\n")
        .await;
    assert_eq!(empty.code, 2, "{empty:?}");
    let unknown = env
        .run(&["profiles", "update", "nope", "--set-key"], "k\n")
        .await;
    assert_eq!(unknown.code, 2, "{unknown:?}");
    assert!(
        unknown.stderr.contains("no profile named nope"),
        "{unknown:?}"
    );
    assert!(fake.secrets().is_empty());
}
