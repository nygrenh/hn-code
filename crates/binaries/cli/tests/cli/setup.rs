//! Setup never consumes script input or starts a daemon without a terminal,
//! and the scripted and terminal paths work against a real `hn-code-master`.

use std::path::{Path, PathBuf};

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
            .run(args, "2\nhn-code://pair?secret=must-not-be-printed\n")
            .await;
        assert_eq!(run.code, 2, "{run:?}");
        assert!(run.stderr.contains("interactive terminal"), "{run:?}");
        assert!(run.stderr.contains("--non-interactive"), "{run:?}");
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
        assert!(run.stderr.contains("hn-code setup"), "{run:?}");
        assert!(!run.stderr.contains("must-not-be-read"), "{run:?}");
        let masters = env.run(&["--json", "masters", "ls"], "").await.json();
        assert_eq!(masters["masters"], serde_json::json!([]));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn help_exposes_setup_and_the_scripted_flags() {
    let env = Env::new();
    for (args, expected) in [
        (&["--help"][..], "setup"),
        (&["profiles", "--help"][..], "setup"),
        (&["invites", "create", "--help"][..], "hn-code://pair"),
        (&["setup", "--help"][..], "--data-dir"),
        (&["setup", "--help"][..], "--non-interactive"),
        (&["setup", "--help"][..], "--api-key-stdin"),
        (&["setup", "--help"][..], "--master-link-stdin"),
    ] {
        let run = env.run(args, "").await;
        assert_eq!(run.code, 0, "{run:?}");
        assert!(run.stdout.contains(expected), "{run:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn scripted_flags_need_non_interactive_and_a_server_choice() {
    let env = Env::new();
    let run = env.run(&["setup", "--local-master"], "").await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stderr.contains("--non-interactive"), "{run:?}");
    let run = env.run(&["setup", "--non-interactive"], "").await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stderr.contains("--local-master"), "{run:?}");
}

/// The `hn-code-master` built next to the `hn-code` under test.
fn master_exe() -> PathBuf {
    crate::master::build_master();
    let hn_code = PathBuf::from(env!("CARGO_BIN_EXE_hn-code"));
    let name = format!("hn-code-master{}", std::env::consts::EXE_SUFFIX);
    let exe = hn_code.with_file_name(name);
    assert!(exe.is_file(), "{} was not built", exe.display());
    exe
}

/// A short-path data directory: the master's admin socket path has a length limit.
fn short_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("hn-code-w2e")
        .tempdir_in(if cfg!(unix) {
            Path::new("/tmp")
        } else {
            Path::new(".")
        })
        .unwrap()
}

/// A git repository with one commit.
fn git_repo(dir: &Path) -> PathBuf {
    let repo = dir.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("README"), "hi\n").unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "."][..],
        &["commit", "-q", "-m", "init"][..],
    ] {
        let status = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    repo
}

/// Stops the local master of `data_dir` when dropped, even if the test fails.
struct StopMaster(PathBuf);

impl Drop for StopMaster {
    fn drop(&mut self) {
        match process_base::LocalMaster::at(master_exe()).stop(&self.0) {
            Ok(_) | Err(_) => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn scripted_setup_starts_a_real_master_and_a_rerun_changes_nothing() {
    let env = Env::new();
    let scratch = short_dir();
    let data = scratch.path().join("m");
    let repo = git_repo(scratch.path());
    let _stop = StopMaster(data.clone());
    let data_arg = data.to_str().unwrap();
    let repo_arg = repo.to_str().unwrap();
    let args = [
        "--json",
        "setup",
        "--non-interactive",
        "--local-master",
        "--data-dir",
        data_arg,
        "--device-name",
        "ci-box",
        "--provider",
        "openrouter",
        "--model",
        "vendor/model",
        "--api-key-stdin",
        "--fallback",
        "vendor/backup",
        "--project-path",
        repo_arg,
        "--session-title",
        "first",
        "--mode",
        "plan",
    ];
    let first = env.run(&args, "sk-test-key\n").await.json();
    assert_eq!(first["device"], "ci-box");
    assert_eq!(first["master"]["created"], true);
    let name = first["master"]["name"].as_str().unwrap();
    assert_eq!(name, "This computer");
    assert_eq!(first["profile"]["name"], "model");
    assert_eq!(first["profile"]["created"], true);
    assert_eq!(first["project"]["created"], true);
    assert_eq!(first["session"]["created"], true);

    let again = env.run(&args, "sk-test-key\n").await.json();
    for part in ["profile", "project", "session"] {
        assert_eq!(again[part]["created"], false, "{part}: {again}");
        assert_eq!(again[part]["id"], first[part]["id"], "{part}");
    }

    let profiles = env.run(&["--json", "profiles", "ls"], "").await.json();
    let listed = profiles["profiles"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{profiles}");
    assert_eq!(listed[0]["has_secret"], true);
    assert!(!profiles.to_string().contains("sk-test-key"));
    let sessions = env.run(&["--json", "sessions", "ls"], "").await.json();
    assert_eq!(
        sessions["sessions"].as_array().unwrap().len(),
        1,
        "{sessions}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn scripted_setup_refuses_a_missing_key_before_changing_anything() {
    let env = Env::new();
    let scratch = short_dir();
    let data = scratch.path().join("m");
    let _stop = StopMaster(data.clone());
    let run = env
        .run(
            &[
                "setup",
                "--non-interactive",
                "--local-master",
                "--data-dir",
                data.to_str().unwrap(),
                "--model",
                "vendor/model",
            ],
            "",
        )
        .await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stderr.contains("API key"), "{run:?}");
    let masters = env.run(&["--json", "masters", "ls"], "").await.json();
    assert_eq!(
        masters["masters"],
        serde_json::json!([]),
        "nothing was paired"
    );
    assert!(!data.exists(), "no server was started");
}

/// Python's standard-library PTY fixture is available in the canonical Nix shell.
#[cfg(unix)]
async fn pty(mode: &str, env: &Env, data: &Path, repo: &Path) -> std::process::Output {
    let mut command = tokio::process::Command::new("python3");
    command
        .args(["-c", include_str!("setup_pty.py"), mode])
        .arg(env!("CARGO_BIN_EXE_hn-code"))
        .arg(env.config_dir())
        .arg(data)
        .arg(repo)
        .env_remove("HN_CODE_MASTER")
        .env_remove("HN_CODE_LOG_FILE")
        .kill_on_drop(true);
    tokio::time::timeout(std::time::Duration::from_secs(240), command.output())
        .await
        .expect("PTY fixture finished within its bound")
        .expect("Python PTY fixture started")
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_wizard_restores_the_terminal_and_starts_nothing() {
    let env = Env::new();
    let scratch = short_dir();
    let data = scratch.path().join("m");
    let output = pty("cancel", &env, &data, scratch.path()).await;
    assert!(output.status.success(), "{output:?}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_wizard_starts_a_real_local_master_and_creates_the_first_session() {
    let env = Env::new();
    let scratch = short_dir();
    let data = scratch.path().join("m");
    let repo = git_repo(scratch.path());
    let _stop = StopMaster(data.clone());
    let output = pty("local", &env, &data, &repo).await;
    assert!(output.status.success(), "{output:?}");
    let projects = env.run(&["--json", "projects", "ls"], "").await.json();
    assert_eq!(
        projects["projects"].as_array().unwrap().len(),
        1,
        "{projects}"
    );
    let profiles = env.run(&["--json", "profiles", "ls"], "").await.json();
    assert_eq!(profiles["profiles"][0]["model"], "test-model", "{profiles}");
    let sessions = env.run(&["--json", "sessions", "ls"], "").await.json();
    assert_eq!(
        sessions["sessions"].as_array().unwrap().len(),
        1,
        "{sessions}"
    );
}

/// A local master that is running, paired and empty (no model, project or session).
async fn paired_master(env: &Env, data: &Path) {
    let paired = env
        .run(
            &[
                "setup",
                "--non-interactive",
                "--local-master",
                "--data-dir",
                data.to_str().unwrap(),
            ],
            "",
        )
        .await;
    assert_eq!(paired.code, 0, "{paired:?}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn bare_hn_code_offers_setup_when_the_registered_master_lacks_a_model_project_or_session() {
    let env = Env::new();
    let scratch = short_dir();
    let data = scratch.path().join("m");
    let _stop = StopMaster(data.clone());
    paired_master(&env, &data).await;
    let output = pty("resume", &env, &data, scratch.path()).await;
    assert!(output.status.success(), "{output:?}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn bare_hn_code_offers_to_start_a_stopped_local_master() {
    let env = Env::new();
    let scratch = short_dir();
    let data = scratch.path().join("m");
    let _stop = StopMaster(data.clone());
    paired_master(&env, &data).await;
    process_base::LocalMaster::at(master_exe())
        .stop(&data)
        .unwrap();
    let output = pty("stopped", &env, &data, scratch.path()).await;
    assert!(output.status.success(), "{output:?}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn topic_wizards_honour_hn_code_data_dir_for_a_running_master() {
    let env = Env::new();
    let scratch = short_dir();
    let data = scratch.path().join("m");
    let _stop = StopMaster(data.clone());
    paired_master(&env, &data).await;
    let output = pty("topic", &env, &data, scratch.path()).await;
    assert!(output.status.success(), "{output:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn bare_hn_code_without_a_keyboard_exits_with_a_message_instead_of_waiting() {
    let env = Env::new();
    let scratch = short_dir();
    let data = scratch.path().join("m");
    let _stop = StopMaster(data.clone());
    paired_master(&env, &data).await;
    let run = env.run(&[], "").await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stderr.contains("needs a terminal"), "{run:?}");
}
