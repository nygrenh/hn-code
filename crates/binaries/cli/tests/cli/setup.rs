//! Setup never consumes script input or starts a daemon without a terminal.

use crate::common::Env;

#[tokio::test(flavor = "multi_thread")]
async fn explicit_wizards_reject_piped_input_without_creating_configuration() {
    for args in [
        &["setup"][..],
        &["--json", "setup"][..],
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
