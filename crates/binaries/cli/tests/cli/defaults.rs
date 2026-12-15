//! `hn-code defaults show|set` and rules that could never apply.

use crate::common::Env;
use crate::fake::{FakeMaster, Options, Seen};
use crate::profiles_script::PROFILE;
use crate::script::SESSION;

async fn paired() -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

#[tokio::test(flavor = "multi_thread")]
async fn show_prints_the_new_user_default_and_says_commands_are_not_sandboxed() {
    let (env, _fake) = paired().await;
    let json = env.run(&["--json", "defaults", "show"], "").await.json();
    assert_eq!(json["mode"], "agent");
    assert_eq!(json["edit"], "allow");
    assert_eq!(json["run_commands"], "allow");
    assert_eq!(json["reads"], "allow");
    assert_eq!(json["commands_sandboxed"], false);
    let text = env.run(&["defaults", "show"], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(
        text.stdout.contains("Run commands without asking"),
        "{}",
        text.stdout
    );
    assert!(text.stdout.contains("not sandbox"), "{}", text.stdout);
    let lower = text.stdout.to_lowercase();
    assert!(
        !lower.contains("network") && !lower.contains("web"),
        "{}",
        text.stdout
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn set_changes_only_the_flags_given_in_one_replace() {
    let (env, fake) = paired().await;
    let set = env
        .run(
            &[
                "--json",
                "defaults",
                "set",
                "--mode",
                "plan",
                "--commands",
                "ask",
                "--profile",
                "default",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(set["mode"], "plan");
    assert_eq!(set["run_commands"], "ask");
    assert_eq!(set["edit"], "allow");
    assert_eq!(set["default_profile"], PROFILE.to_string());
    assert_eq!(set["default_profile_name"], "default");
    let sent: Vec<_> = fake
        .seen()
        .into_iter()
        .filter(|seen| matches!(seen, Seen::SetDefaults(_)))
        .collect();
    assert_eq!(sent.len(), 1, "one replace");
    let cleared = env
        .run(&["--json", "defaults", "set", "--clear-profile"], "")
        .await
        .json();
    assert_eq!(cleared["default_profile"], serde_json::Value::Null);
    assert_eq!(cleared["mode"], "plan");
}

#[tokio::test(flavor = "multi_thread")]
async fn set_refuses_no_flags_and_an_unknown_profile_before_changing_anything() {
    let (env, fake) = paired().await;
    let none = env.run(&["defaults", "set"], "").await;
    assert_ne!(none.code, 0, "{none:?}");
    assert!(none.stderr.contains("nothing to change"), "{none:?}");
    let unknown = env
        .run(&["defaults", "set", "--profile", "no-such-profile"], "")
        .await;
    assert_ne!(unknown.code, 0, "{unknown:?}");
    assert!(
        !fake
            .seen()
            .iter()
            .any(|seen| matches!(seen, Seen::SetDefaults(_))),
        "nothing was sent"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_allow_rule_that_does_nothing_is_refused_before_sending() {
    let (env, fake) = paired().await;
    for rule in ["*:read_workspace", "fetch:network", "*:external"] {
        let refused = env
            .run(
                &["policy", "set", &SESSION.to_string(), "--allow", rule],
                "",
            )
            .await;
        assert_ne!(refused.code, 0, "{rule}: {refused:?}");
        assert!(
            refused.stderr.contains("would do nothing"),
            "{rule}: {refused:?}"
        );
    }
    assert!(fake.seen().is_empty());
}
