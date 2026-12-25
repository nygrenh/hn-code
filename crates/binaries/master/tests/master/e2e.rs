//! The P3 slice end to end: real `hn-code-master` and `hn-code` processes, a fake
//! OpenAI-compatible server, pairing through a pipe, a streamed turn, and shutdown.

use httpmock::{Method::POST, MockServer};

use crate::common::{Dirs, MASTER_EXE, Run, cli_exe, repo};

const API_KEY: &str = "sk-e2e-very-secret-key";
const REPLY: &str = "Hello from the mock model.";

/// The reply as an SSE stream in several chunks, then usage and `[DONE]`.
fn sse_reply() -> String {
    let mut body = String::new();
    for piece in ["Hello ", "from the ", "mock model."] {
        body.push_str(&format!(
            "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{piece}\"}},\"finish_reason\":null}}]}}\n\n"
        ));
    }
    body.push_str(
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
         data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":5,\"total_tokens\":12}}\n\n\
         data: [DONE]\n\n",
    );
    body
}

/// `hn-code-master invite | hn-code masters add`, through a real shell pipe.
pub(crate) async fn pair(dirs: &Dirs) -> Run {
    let mut command = tokio::process::Command::new("sh");
    dirs.master_env(&mut command);
    dirs.cli_env(&mut command);
    command
        .arg("-c")
        .arg("\"$0\" invite --label e2e | \"$1\" --json masters add --label e2e")
        .arg(MASTER_EXE)
        .arg(cli_exe())
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(crate::common::RUN_BOUND, command.output())
        .await
        .unwrap()
        .unwrap();
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

fn id(value: &serde_json::Value, path: &[&str]) -> String {
    let mut value = value;
    for key in path {
        value = &value[*key];
    }
    value
        .as_str()
        .unwrap_or_else(|| panic!("{path:?} in {value}"))
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_project_session_streamed_turn_follow_stop_and_shutdown() {
    let model = MockServer::start_async().await;
    let completions = model
        .mock_async(|when, then| {
            when.method(POST)
                .path("/v1/chat/completions")
                .header("authorization", format!("Bearer {API_KEY}"));
            then.status(200)
                .header("content-type", "text/event-stream")
                .body(sse_reply());
        })
        .await;
    let dirs = Dirs::new();
    // A fixed port, so the paired endpoint stays valid across the restart below.
    let listen = loopback_base::free_address().unwrap().to_string();
    let master = dirs.start_master_on("master", &listen).await;

    let paired = pair(&dirs).await;
    let paired = paired.json();
    assert_eq!(paired["master"]["label"], "e2e");

    let repo = repo(&dirs);
    let project = dirs
        .cli(
            &["--json", "projects", "add", "repo", repo.to_str().unwrap()],
            "",
        )
        .await
        .json();
    let project = id(&project, &["project", "id"]);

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
    assert_eq!(profile["profile"]["has_secret"], true);
    let profile = id(&profile, &["profile", "id"]);

    let session = dirs
        .cli(
            &[
                "--json",
                "sessions",
                "new",
                "--project",
                &project,
                "--title",
                "e2e",
                "--mode",
                "ask",
                "--profile",
                &profile,
            ],
            "",
        )
        .await
        .json();
    let session = id(&session, &["session", "id"]);

    let turn = dirs
        .cli(
            &[
                "--json",
                "send",
                "--wait",
                "--session",
                &session,
                "hi there",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(turn["turn"]["outcome"], "completed", "{turn}");
    assert_eq!(turn["turn"]["text"], REPLY, "{turn}");
    completions.assert_async().await;

    let followed = dirs
        .cli(
            &["--json", "follow", "--session", &session, "--replay-only"],
            "",
        )
        .await;
    assert_eq!(followed.code, 0, "{followed:?}");
    assert!(followed.stdout.contains(REPLY), "{followed:?}");
    assert!(followed.stdout.contains("hi there"), "{followed:?}");

    let stopped = dirs
        .cli(&["--json", "stop", "--session", &session], "")
        .await;
    assert_eq!(stopped.code, 0, "{stopped:?}");

    // A second master on the same data directory is refused while the first runs.
    let second = dirs.master(&["serve", "--listen", "127.0.0.1:0"]).await;
    assert_eq!(second.code, 3, "{second:?}");
    assert!(second.stderr.contains("stop it first"), "{second:?}");
    assert!(second.stderr.contains("(pid "), "{second:?}");

    let status = master.terminate().await;
    assert!(status.success(), "{status}: {}", dirs.logs());
    assert!(!dirs.data().join("admin.sock").exists());

    // The lock went with the process: the same directory starts again, keeps its data
    // and still refuses a concurrent master.
    let restarted = dirs.start_master_on("restarted", &listen).await;
    let listed = dirs.cli(&["--json", "sessions", "ls"], "").await.json();
    let sessions = listed["sessions"].as_array().unwrap();
    assert!(
        sessions.iter().any(|row| row["id"] == session.as_str()),
        "{listed}"
    );
    let third = dirs.master(&["serve", "--listen", "127.0.0.1:0"]).await;
    assert_eq!(third.code, 3, "{third:?}");
    assert!(third.stderr.contains("stop it first"), "{third:?}");
    let status = restarted.terminate().await;
    assert!(status.success(), "{status}: {}", dirs.logs());

    // Master and CLI debug logs, stderr captures and the client registry hold no key.
    let logs = dirs.logs();
    assert!(logs.contains("master listening"), "{logs}");
    assert!(!logs.contains(API_KEY), "the provider key was logged");
    let db = dirs.config().join("client.db");
    assert!(db.exists(), "client.db missing");
    for path in [db.clone(), dirs.config().join("client.db-wal")] {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let leaked = bytes
            .windows(API_KEY.len())
            .any(|window| window == API_KEY.as_bytes());
        assert!(!leaked, "{} holds the provider key", path.display());
    }
}
