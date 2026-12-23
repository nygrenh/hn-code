//! P4 end to end: a mock OpenAI server runs a script that calls `run_command` in Agent
//! mode, the call waits for approval, `hn-code approve` lets it run in the project folder, the turn
//! completes and records the change; then `hn-code exec` runs there too. Archive refuses
//! work until unarchive; delete removes the session directory and leaves the folder.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use httpmock::{Method::POST, MockServer};

use crate::common::{Dirs, MASTER_EXE, Run, cli_exe};

const API_KEY: &str = "sk-tools-very-secret-key";
const FINAL: &str = "The tests ran.";
const MARKER: &str = "made-by-tool";
/// Bound of each poll below.
const POLL: Duration = Duration::from_secs(60);

/// One script whose `run_command` creates the marker file.
fn sse_tool_call() -> String {
    let arguments =
        format!("{{\\\"code\\\":\\\"await tools.run_command(command='touch {MARKER}')\\\"}}");
    format!(
        "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"tool_calls\":[{{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{{\"name\":\"run_script\",\"arguments\":\"{arguments}\"}}}}]}}}}]}}\n\n\
         data: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\n\
         data: [DONE]\n\n"
    )
}

fn sse_text() -> String {
    format!(
        "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{FINAL}\"}},\"finish_reason\":null}}]}}\n\n\
         data: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\n\
         data: [DONE]\n\n"
    )
}

/// A real git repository on branch `trunk` with one commit.
pub(crate) fn git_repo(dirs: &Dirs) -> PathBuf {
    let repo = dirs.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "trunk"]);
    std::fs::write(repo.join("README"), "hello\n").unwrap();
    git(&repo, &["add", "README"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=hn-code",
            "-c",
            "user.email=hn-code@example.invalid",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );
    repo
}

pub(crate) fn git(repo: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?} failed");
    String::from_utf8(output.stdout).unwrap()
}

/// The user's index, refs and stash, which no session may write.
fn git_state(repo: &Path) -> (Vec<u8>, String, String) {
    (
        std::fs::read(repo.join(".git").join("index")).unwrap(),
        git(repo, &["for-each-ref"]),
        git(repo, &["stash", "list"]),
    )
}

async fn pair(dirs: &Dirs) {
    let mut command = tokio::process::Command::new("sh");
    dirs.master_env(&mut command);
    dirs.cli_env(&mut command);
    command
        .arg("-c")
        .arg("\"$0\" invite --label tools | \"$1\" --json masters add --label tools")
        .arg(MASTER_EXE)
        .arg(cli_exe())
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(crate::common::RUN_BOUND, command.output())
        .await
        .unwrap()
        .unwrap();
    assert!(output.status.success(), "pairing failed: {output:?}");
}

pub(crate) fn text(value: &serde_json::Value, path: &[&str]) -> String {
    let mut value = value;
    for key in path {
        value = &value[*key];
    }
    value
        .as_str()
        .unwrap_or_else(|| panic!("{path:?} in {value}"))
        .to_owned()
}

/// Repeats `probe` until it yields a value, failing after [`POLL`].
async fn poll<T>(dirs: &Dirs, what: &str, mut probe: impl AsyncFnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + POLL;
    loop {
        if let Some(value) = probe().await {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {}",
            dirs.logs()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_run_command_runs_in_the_project_folder_and_exec_follows() {
    let model = MockServer::start_async().await;
    let call = model
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/chat/completions")
                .body_excludes("\"role\":\"tool\"");
            then.status(200)
                .header("content-type", "text/event-stream")
                .body(sse_tool_call());
        })
        .await;
    let answer = model
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/chat/completions")
                .body_includes("\"role\":\"tool\"");
            then.status(200)
                .header("content-type", "text/event-stream")
                .body(sse_text());
        })
        .await;
    crate::common::helper_exe();
    let dirs = Dirs::new();
    let master = dirs.start_master("tools").await;
    pair(&dirs).await;
    let repo = git_repo(&dirs);
    let state = git_state(&repo);
    let project = dirs
        .cli(
            &["--json", "projects", "add", "repo", repo.to_str().unwrap()],
            "",
        )
        .await
        .json();
    let project = text(&project, &["project", "id"]);
    let base_url = model.base_url();
    let profile = dirs
        .cli(
            &[
                "--json",
                "profiles",
                "add",
                "mock",
                "--provider",
                "openai",
                "--model",
                "mock-model",
                "--base-url",
                &base_url,
            ],
            &format!("{API_KEY}\n"),
        )
        .await
        .json();
    let profile = text(&profile, &["profile", "id"]);
    // The master's own default runs commands without asking; this test needs the approval.
    let asking = dirs
        .cli(
            &["defaults", "set", "--edit", "ask", "--commands", "ask"],
            "",
        )
        .await;
    assert_eq!(asking.code, 0, "{asking:?}");
    let session = dirs
        .cli(
            &[
                "--json",
                "sessions",
                "new",
                "--project",
                &project,
                "--mode",
                "agent",
                "--profile",
                &profile,
            ],
            "",
        )
        .await
        .json();
    let session = text(&session, &["session", "id"]);

    let sent = dirs
        .cli(
            &["--json", "send", "--session", &session, "run the tests"],
            "",
        )
        .await;
    assert_eq!(sent.code, 0, "{sent:?}");
    let approval = poll(&dirs, "a pending approval", async || {
        let listed = dirs
            .cli(&["--json", "approvals", "--session", &session], "")
            .await
            .json();
        listed["approvals"]
            .as_array()
            .and_then(|rows| rows.first())
            .map(|row| {
                assert_eq!(row["tool"], "run_command", "{row}");
                assert_eq!(row["state"], "pending", "{row}");
                text(row, &["approval"])
            })
    })
    .await;
    assert!(
        !repo.join(MARKER).exists(),
        "nothing ran before the approval"
    );
    let approved = dirs
        .cli(&["--json", "approve", &session, &approval], "")
        .await
        .json();
    assert_eq!(approved["outcome"], "approved", "{approved}");

    let followed: Run = poll(&dirs, "the turn to finish", async || {
        let followed = dirs
            .cli(
                &["--json", "follow", "--session", &session, "--replay-only"],
                "",
            )
            .await;
        let finished = followed.stdout.contains(FINAL)
            && followed.stdout.lines().any(|line| {
                serde_json::from_str::<serde_json::Value>(line)
                    .is_ok_and(|record| record["type"] == "turn_finished")
            });
        finished.then_some(followed)
    })
    .await;
    assert_eq!(followed.code, 0, "{followed:?}");
    assert!(
        repo.join(MARKER).is_file(),
        "the command ran in the project folder: {}",
        dirs.logs()
    );
    let finished: serde_json::Value = followed
        .stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|record| record["type"] == "turn_finished")
        .unwrap();
    assert_eq!(finished["changes"]["files_total"], 1, "{finished}");
    assert_eq!(
        finished["changes"]["files"][0]["path"], MARKER,
        "{finished}"
    );
    assert_eq!(git_state(&repo), state);
    // The untitled session's auto-title request also matches `call`.
    assert!(call.calls_async().await >= 1, "the tool call was requested");
    answer.assert_async().await;

    let executed = dirs
        .cli(
            &[
                "--json",
                "exec",
                &session,
                "--wait",
                "--",
                "sh",
                "-c",
                "pwd -P; ls",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(executed["result"]["outcome"], "succeeded", "{executed}");
    assert_eq!(executed["result"]["exit_code"], 0, "{executed}");
    let preview = text(&executed, &["result", "output_preview"]);
    assert!(preview.contains(MARKER), "{executed}");
    let folder = repo.canonicalize().unwrap();
    assert!(preview.starts_with(folder.to_str().unwrap()), "{executed}");

    // Lifecycle: an archived session refuses work, unarchive restores it, delete removes
    // the session directory.
    // The auto-title job may still hold the session busy for a moment.
    poll(&dirs, "the session to archive", async || {
        let archived = dirs
            .cli(&["--json", "sessions", "archive", &session], "")
            .await;
        (archived.code == 0).then_some(())
    })
    .await;
    let refused = dirs
        .cli(&["--json", "send", "--session", &session, "more"], "")
        .await;
    assert_ne!(
        refused.code, 0,
        "an archived session refuses work: {refused:?}"
    );
    let unarchived = dirs
        .cli(&["--json", "sessions", "unarchive", &session], "")
        .await;
    assert_eq!(unarchived.code, 0, "{unarchived:?}");
    let deleted = dirs
        .cli(&["--json", "sessions", "delete", &session, "--yes"], "")
        .await;
    assert_eq!(deleted.code, 0, "{deleted:?}");
    assert_eq!(text(&deleted.json(), &["deleted"]), session);
    assert!(
        !dirs.data().join("sessions").join(&session).exists(),
        "the session directory is removed"
    );
    assert!(repo.join(MARKER).is_file() && repo.join("README").is_file());
    assert_eq!(git_state(&repo), state);

    let status = master.terminate().await;
    assert!(status.success(), "{status}: {}", dirs.logs());
    assert!(
        !dirs.logs().contains(API_KEY),
        "the provider key was logged"
    );
}
