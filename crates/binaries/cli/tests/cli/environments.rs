//! `hn-code projects env …` and command rules bound to an environment.

use protocol::EnvironmentProblemW;

use crate::common::{Env, Run};
use crate::environments_script::{Environment, IDENTITY, SOURCE};
use crate::fake::{FakeMaster, Options, hex};
use crate::script::{APPROVAL, PROJECT, SESSION};

async fn paired(environment: Environment) -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options {
        environment,
        ..Options::default()
    })
    .await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

/// `hn-code projects env <args>` for the one project.
async fn run(env: &Env, json: bool, command: &str, rest: &[&str]) -> Run {
    let project = PROJECT.to_string();
    let mut args = if json { vec!["--json"] } else { Vec::new() };
    args.extend(["projects", "env", command, &project]);
    args.extend(rest);
    env.run(&args, "").await
}

fn identity() -> String {
    hex(&IDENTITY.into_bytes())
}

fn source() -> String {
    hex(&SOURCE.into_bytes())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_environment_is_reviewed_captured_activated_and_cleared() {
    let (env, _fake) = paired(Environment::default()).await;
    let baseline = run(&env, false, "show", &[]).await;
    assert_eq!(baseline.code, 0, "{baseline:?}");
    assert!(baseline.stdout.contains("the master's own environment"));

    let configured = run(&env, true, "configure", &["--input", "nix"]).await;
    let configured = configured.json();
    assert_eq!(configured["environment"]["shell"], "default");
    assert_eq!(configured["environment"]["inputs"][0], "nix");
    let again = run(&env, true, "configure", &["--shell", "ci"])
        .await
        .json();
    assert_eq!(again["environment"]["shell"], "ci");
    assert_eq!(again["environment"]["inputs"][0], "nix", "kept");

    let review = run(&env, false, "inspect", &[]).await;
    assert_eq!(review.code, 0, "{review:?}");
    for part in ["flake.nix", "nix and 6 more", "CC, PATH", &source()] {
        assert!(review.stdout.contains(part), "{part}: {}", review.stdout);
    }
    assert!(review.stderr.contains("runs this project's Nix code"));

    let captured = run(&env, false, "capture", &[&source()]).await;
    assert_eq!(captured.code, 0, "{captured:?}");
    assert!(captured.stdout.contains("ready to use"), "{captured:?}");
    assert!(
        captured
            .stderr
            .contains(&format!("activate {PROJECT} {}", identity()))
    );

    let active = run(&env, true, "activate", &[&identity()]).await.json();
    assert_eq!(
        active["environment"]["active"]["capture"]["environment"],
        identity()
    );
    assert_eq!(active["source"], "current");
    // The session's rule was made in the baseline.
    assert_eq!(
        active["inactive_rules"][0]["rule"],
        "run_command:run_process:argv=cargo"
    );
    assert_eq!(
        active["inactive_rules"][0]["environment"],
        serde_json::Value::Null
    );

    let cleared = run(&env, true, "clear", &[]).await.json();
    assert_eq!(cleared["status"], "baseline");
    assert_eq!(cleared["environment"], serde_json::Value::Null);
    assert_eq!(cleared["inactive_rules"], serde_json::json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_capture_exits_like_a_failed_turn_and_says_why() {
    let mut environment = Environment::active();
    environment.fails = Some(EnvironmentProblemW::EVALUATION);
    let (env, _fake) = paired(environment).await;
    let failed = run(&env, false, "capture", &[&source()]).await;
    assert_eq!(failed.code, 8, "{failed:?}");
    assert!(failed.stdout.contains("Nix could not build the dev shell"));
    assert!(failed.stdout.contains("attribute 'cowsay' missing"));
    assert!(
        failed
            .stdout
            .contains("Commands use the captured dev shell"),
        "the active one stays: {}",
        failed.stdout
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_source_is_shown_and_refused_unless_it_is_accepted() {
    let mut environment = Environment::active();
    environment.changed = true;
    let (env, _fake) = paired(environment).await;
    let shown = run(&env, false, "show", &[]).await;
    assert!(shown.stdout.contains("is stale"), "{shown:?}");
    let refused = run(&env, false, "activate", &[&identity()]).await;
    assert_eq!(refused.code, 12, "{refused:?}");
    assert!(refused.stderr.contains("the source changed"), "{refused:?}");
    let accepted = run(&env, true, "activate", &[&identity(), "--accept-stale"])
        .await
        .json();
    assert_eq!(
        accepted["environment"]["active"]["accepts_changed_source"],
        true
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_malformed_identity_is_refused_before_connecting() {
    let (env, fake) = paired(Environment::active()).await;
    let accepted = fake.accepted();
    for command in ["capture", "activate"] {
        let refused = run(&env, false, command, &["e1e1"]).await;
        assert_eq!(refused.code, 2, "{refused:?}");
    }
    assert_eq!(fake.accepted(), accepted);
}

#[tokio::test(flavor = "multi_thread")]
async fn remembered_command_rules_name_the_active_environment() {
    let (env, fake) = paired(Environment::active()).await;
    let approve = |rule: &'static str| {
        let ids = [SESSION.to_string(), APPROVAL.to_string()];
        let env = &env;
        async move {
            let [session, approval] = &ids;
            let args = ["approve", session, approval, "--remember", rule];
            let answered = env.run(&args, "").await;
            assert_eq!(answered.code, 0, "{answered:?}");
        }
    };
    approve("run_command:run_process:argv=cargo").await;
    approve("edit:write_workspace").await;
    let bound: Vec<_> = fake
        .responses()
        .into_iter()
        .map(|response| response.remember.unwrap().environment)
        .collect();
    assert_eq!(bound, [Some(IDENTITY), None]);
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_rules_for_commands_name_the_active_environment() {
    let (env, fake) = paired(Environment::active()).await;
    let session = SESSION.to_string();
    let set = env
        .run(&["policy", "set", &session, "--allow", "*:run_process"], "")
        .await;
    assert_eq!(set.code, 0, "{set:?}");
    assert_eq!(fake.bound_rules(), [Some(IDENTITY)]);
}
