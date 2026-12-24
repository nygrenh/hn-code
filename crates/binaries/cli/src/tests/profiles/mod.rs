//! Profile and model flags: parsing, price units and the update merge.
use crate::prelude::*;

use clap::error::ErrorKind as ClapKind;
use client_runtime::MasterKey;
use client_state::re_exports::ProfileId;
use client_state::view::{
    BaseUrlChange, ContextWindow, CostView, Mutation, OpenRouterView, ProfileParams, ProfileView,
    ProviderView, Q, ReasoningChoice, ReasoningLevel, SortBy, WindowSource,
};

use crate::args::{Command, ModelsCommand, ProfilesCommand, ProfilesUpdate, parse, usd_per_mtok};
use crate::commands::profiles::update_of;

const UUID: &str = "00000000-0000-4000-8000-000000000001";

fn update_args(flags: &[&str]) -> ProfilesUpdate {
    let args = ["hn-code", "profiles", "update", UUID]
        .iter()
        .chain(flags)
        .copied();
    match parse(args).unwrap().command {
        Some(Command::Profiles(ProfilesCommand::Update(update))) => update,
        other => panic!("not an update: {other:?}"),
    }
}

fn routed() -> ProfileView {
    ProfileView {
        id: Q::new(
            MasterKey::from_bytes([2; 32]).master_id(),
            ProfileId::from_bytes([1; 16]),
        ),
        name: String::from("routed"),
        provider: ProviderView::OpenRouter(Box::new(OpenRouterView {
            fallback_models: vec![String::from("a/b")],
            sort: Some(SortBy::Price),
            ..OpenRouterView::default()
        })),
        model: String::from("m"),
        base_url: Some(String::from("https://example.invalid")),
        server: client_state::re_exports::ServerAddress::of_url("http://localhost:1")
            .expect("server"),
        params: ProfileParams {
            max_output_tokens: Some(100),
            ..ProfileParams::default()
        },
        has_secret: true,
        revision: 7,
    }
}

#[test]
fn prices_are_usd_per_million_tokens_exact_to_one_pico_per_token() {
    assert_eq!(usd_per_mtok("1.25"), Ok(CostView::from_pico(1_250_000)));
    assert_eq!(usd_per_mtok("10"), Ok(CostView::from_pico(10_000_000)));
    assert_eq!(usd_per_mtok("0.000001"), Ok(CostView::from_pico(1)));
    assert_eq!(usd_per_mtok("0.5000000"), Ok(CostView::from_pico(500_000)));
    for bad in [
        "",
        ".5",
        "1.",
        "-1",
        "1e3",
        "$1",
        "0.0000001",
        "99999999999999999999",
    ] {
        assert!(usd_per_mtok(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn profile_and_model_flags_parse_or_refuse() {
    let parses = |args: &[&str]| parse(["hn-code"].iter().chain(args).copied()).is_ok();
    let fails = |args: &[&str]| {
        parse(["hn-code"].iter().chain(args).copied())
            .err()
            .map(|error| error.kind())
    };
    assert!(parses(&["models", "ls"]));
    assert!(parses(&[
        "models",
        "ls",
        "--provider",
        "openai",
        "--reasoning"
    ]));
    assert_eq!(
        fails(&["models", "ls", "--limit", "1001"]),
        Some(ClapKind::ValueValidation)
    );
    assert_eq!(
        fails(&[
            "profiles",
            "update",
            UUID,
            "--base-url",
            "x",
            "--clear-base-url"
        ]),
        Some(ClapKind::ArgumentConflict)
    );
    assert_eq!(
        fails(&[
            "profiles",
            "update",
            UUID,
            "--hide-reasoning",
            "--show-reasoning"
        ]),
        Some(ClapKind::ArgumentConflict)
    );
    assert_eq!(
        fails(&[
            "profiles",
            "add",
            "p",
            "--provider",
            "openrouter",
            "--model",
            "m",
            "--sort",
            "cheapest",
        ]),
        Some(ClapKind::InvalidValue)
    );
    let models = parse(["hn-code", "models", "ls"]).unwrap();
    assert!(matches!(
        models.command,
        Some(Command::Models(ModelsCommand::Ls(ls))) if ls.limit == 50 && !ls.tools
    ));
}

#[test]
fn update_keeps_unflagged_settings_and_replaces_given_ones() {
    let current = routed();
    let Ok(Mutation::UpdateProfile {
        expected_revision,
        params,
        openrouter,
        base_url,
        name,
        ..
    }) = update_of(
        &current,
        update_args(&["--ignore", "x", "--reasoning", "max", "--clear-base-url"]),
    )
    else {
        panic!("expected an update");
    };
    assert_eq!(expected_revision, 7);
    assert_eq!(name, None);
    assert_eq!(base_url, BaseUrlChange::Clear);
    let params = params.unwrap();
    assert_eq!(params.max_output_tokens, Some(100));
    assert_eq!(
        params.reasoning,
        ReasoningChoice::Effort(ReasoningLevel::Max)
    );
    let openrouter = openrouter.unwrap();
    assert_eq!(openrouter.fallback_models, ["a/b"]);
    assert_eq!(openrouter.sort, Some(SortBy::Price));
    assert_eq!(openrouter.ignore, ["x"]);

    // Only a name: parameters and routing are left out of the change.
    let Ok(Mutation::UpdateProfile {
        params, openrouter, ..
    }) = update_of(&current, update_args(&["--name", "n"]))
    else {
        panic!("expected an update");
    };
    assert!(params.is_none() && openrouter.is_none());
}

#[test]
fn update_refuses_empty_conflicting_or_misplaced_routing() {
    let current = routed();
    let usage = |flags: &[&str], profile: &ProfileView| {
        update_of(profile, update_args(flags))
            .map(|_| ())
            .unwrap_err()
            .kind()
    };
    assert_eq!(usage(&[], &current), ErrorKind::Usage);
    assert_eq!(
        usage(&["--only", "a", "--ignore", "a"], &current),
        ErrorKind::Usage
    );
    // The clear drops the current sort, so a partition alone is refused.
    assert_eq!(
        usage(&["--clear-routing", "--sort-partition", "model"], &current),
        ErrorKind::Usage
    );
    let openai = ProfileView {
        provider: ProviderView::OpenAi,
        ..routed()
    };
    assert_eq!(usage(&["--no-fallbacks"], &openai), ErrorKind::Usage);
    assert_eq!(usage(&["--clear-routing"], &openai), ErrorKind::Usage);
}

#[test]
fn profiles_resolve_by_name_or_id_and_refuse_unknown_or_ambiguous() {
    use crate::commands::profiles::resolve_profile;
    let one = routed();
    let mut twin = routed();
    twin.id = Q::new(one.id.master(), ProfileId::from_bytes([2; 16]));
    let id = one.id.id().to_string();
    let both = || vec![one.clone(), twin.clone()];
    assert_eq!(resolve_profile(both(), &id).unwrap().id, one.id);
    assert_eq!(
        resolve_profile(both(), "routed").unwrap_err().kind(),
        ErrorKind::Usage
    );
    assert_eq!(
        resolve_profile(both(), "nope").unwrap_err().kind(),
        ErrorKind::Usage
    );
    assert_eq!(resolve_profile(vec![one], "routed").unwrap().name, "routed");
}

#[test]
fn set_key_alone_counts_as_no_field_change() {
    assert!(!update_args(&["--set-key"]).changes_fields());
    assert!(update_args(&["--set-key", "--name", "n"]).changes_fields());
    assert!(update_args(&["--clear-routing"]).changes_fields());
}

#[test]
fn auth_hint_names_the_profile_and_the_fix() {
    use crate::commands::turns::auth_hint;
    let hint = auth_hint(Some("work"));
    assert!(
        hint.contains("\"work\"") && hint.contains("--set-key"),
        "{hint}"
    );
    assert!(auth_hint(None).contains("--set-key"));
}

/// The parameters an update with `flags` sends for a profile whose window has `source`.
fn params_sent(source: WindowSource, flags: &[&str]) -> Option<ProfileParams> {
    let mut current = routed();
    current.params.context_window = Some(ContextWindow {
        tokens: 8_192,
        source,
    });
    match update_of(&current, update_args(flags)) {
        Ok(Mutation::UpdateProfile { params, .. }) => params,
        other => panic!("expected an update: {other:?}"),
    }
}

#[test]
fn a_new_model_or_address_drops_only_a_reported_window() {
    let moves: [&[&str]; 3] = [
        &["--model", "other"],
        &["--base-url", "https://other.invalid"],
        &["--clear-base-url"],
    ];
    for flags in moves {
        for source in [WindowSource::Catalogue, WindowSource::Server] {
            let params = params_sent(source, flags).expect("the window is cleared");
            assert_eq!(params.context_window, None);
            assert_eq!(params.max_output_tokens, Some(100));
        }
        assert_eq!(params_sent(WindowSource::User, flags), None);
    }
}

#[test]
fn a_new_model_with_an_explicit_window_uses_it() {
    for source in [
        WindowSource::Catalogue,
        WindowSource::Server,
        WindowSource::User,
    ] {
        let flags = ["--model", "other", "--context-window", "4096"];
        let window = params_sent(source, &flags).and_then(|params| params.context_window);
        assert_eq!(
            window,
            Some(ContextWindow {
                tokens: 4_096,
                source: WindowSource::User,
            })
        );
    }
}

#[test]
fn an_unrelated_or_repeated_value_keeps_the_window_and_its_source() {
    let source = WindowSource::Catalogue;
    assert_eq!(params_sent(source, &["--name", "n"]), None);
    assert_eq!(params_sent(source, &["--model", "m"]), None);
    let params = params_sent(source, &["--reasoning", "high"]).expect("reasoning changes");
    assert_eq!(
        params.context_window,
        Some(ContextWindow {
            tokens: 8_192,
            source,
        })
    );
}
