//! Setup never consumes script input or starts a daemon without a terminal.

use crate::common::Env;

#[tokio::test(flavor = "multi_thread")]
async fn explicit_wizards_reject_piped_input_without_creating_configuration() {
    for args in [
        &["setup"][..],
        &["--json", "setup"][..],
        &["projects", "setup"][..],
        &["sessions", "setup"][..],
        &["invites", "setup"][..],
        &["policy", "setup"][..],
        &["--json", "projects", "setup"][..],
        &["--json", "sessions", "setup"][..],
        &["--json", "invites", "setup"][..],
        &["--json", "policy", "setup"][..],
        &["profiles", "setup"][..],
        &["--json", "profiles", "setup"][..],
    ] {
        let env = Env::new();
        let run = env
            .run(args, "2\ntau://pair?secret=must-not-be-printed\n")
            .await;
        assert_eq!(run.code, 2, "{run:?}");
        assert!(run.stderr.contains("interactive terminal"), "{run:?}");
        assert!(!run.stderr.contains("must-not-be-printed"), "{run:?}");
        assert!(!env.config_dir().exists(), "wizard created configuration");
        assert!(run.stdout.is_empty(), "{run:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn first_launch_in_a_pipe_prints_setup_guidance_without_prompting() {
    for args in [&[][..], &["--json"][..]] {
        let env = Env::new();
        let run = env.run(args, "must-not-be-read\n").await;
        assert_eq!(run.code, 2, "{run:?}");
        assert!(run.stderr.contains("tau setup"), "{run:?}");
        assert!(!run.stderr.contains("Choice"), "{run:?}");
        assert!(!run.stderr.contains("must-not-be-read"), "{run:?}");
        let masters = env.run(&["--json", "masters", "ls"], "").await.json();
        assert_eq!(masters["masters"], serde_json::json!([]));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn help_exposes_setup_and_connection_url_commands() {
    let env = Env::new();
    for (args, expected) in [
        (&["--help"][..], "setup"),
        (&["profiles", "--help"][..], "setup"),
        (&["invites", "create", "--help"][..], "tau://pair"),
        (&["setup", "--help"][..], "--data-dir"),
    ] {
        let run = env.run(args, "").await;
        assert_eq!(run.code, 0, "{run:?}");
        assert!(run.stdout.contains(expected), "{run:?}");
    }
}

/// Python's standard-library PTY fixture is available in the canonical Nix shell.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_prompts_keep_the_reader_and_restore_echo_on_exit() {
    let env = Env::new();
    let mut command = tokio::process::Command::new("python3");
    command
        .args([
            "-c",
            include_str!("setup_pty.py"),
            env!("CARGO_BIN_EXE_tau"),
        ])
        .arg(env.config_dir())
        .env_remove("TAU_MASTER")
        .env_remove("TAU_LOG_FILE")
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(40), command.output())
        .await
        .expect("PTY fixture finished within its bound")
        .expect("Python PTY fixture started");
    assert!(output.status.success(), "{output:?}");
}

/// Exercise wizard prompt transitions over a terminal and real loopback secure channel.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn guided_wizards_review_mutations_and_drain_on_cancel() {
    use crate::fake::{FakeMaster, Options, Seen};
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    let mut command = tokio::process::Command::new("python3");
    command
        .args([
            "-c",
            include_str!("setup_pty.py"),
            env!("CARGO_BIN_EXE_tau"),
        ])
        .arg(env.config_dir())
        .arg("guided")
        .env_remove("TAU_MASTER")
        .env_remove("TAU_SESSION")
        .env_remove("TAU_LOG_FILE")
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(55), command.output())
        .await
        .expect("guided PTY fixture finished within bound")
        .expect("Python started");
    assert!(output.status.success(), "{output:?}");
    let mut seen = fake.seen();
    assert_eq!(seen.len(), 3);
    let Seen::AddProfile {
        kind,
        params,
        openrouter,
    } = seen.remove(0)
    else {
        panic!("the model wizard must add a profile first");
    };
    assert_eq!(kind, protocol::ProviderKindCode::OPENAI);
    assert_eq!(params.reasoning.mode, protocol::ReasoningModeCode::OFF);
    assert!(openrouter.is_none());
    assert_eq!(
        seen,
        [
            Seen::CreateInvite {
                label: "new-device".to_owned(),
                ttl_s: 60,
            },
            Seen::SetPolicy { add: 0, remove: 0 }
        ]
    );
}
