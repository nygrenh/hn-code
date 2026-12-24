//! Approvals and workspace-lane subcommands: JSON shapes, exit codes and the
//! arguments refused before anything is sent.

use protocol::{Decision, RuleMatcher};

use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::script::{APPROVAL, LATE_APPROVAL, PROPOSED, SESSION, WINNER, long_args};

async fn paired() -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

fn error_json(stderr: &str) -> serde_json::Value {
    serde_json::from_str(stderr.lines().last().unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn approvals_lists_pending_approvals_as_json_and_text() {
    let (env, _fake) = paired().await;
    let listed = env.run(&["--json", "approvals"], "").await.json();
    let approval = &listed["approvals"][0];
    assert_eq!(approval["approval"], APPROVAL.to_string());
    assert_eq!(approval["session"], SESSION.to_string());
    assert_eq!(approval["tool"], "run_command");
    assert_eq!(approval["state"], "pending");
    assert_eq!(approval["effects"][0], "run_process");
    assert!(approval["by"].is_null());
    let text = env.run(&["approvals"], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(text.stdout.contains(&APPROVAL.to_string()), "{text:?}");
    assert!(text.stdout.contains("run_command"), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn approvals_mark_a_preview_and_full_reads_the_exact_arguments() {
    let fake = FakeMaster::start(Options {
        long_args: true,
        ..Options::default()
    })
    .await;
    let env = Env::new();
    env.pair(&fake).await;
    let text = env.run(&["approvals"], "").await;
    assert!(
        text.stdout.contains("incomplete preview of the arguments"),
        "{text:?}"
    );
    let listed = env.run(&["--json", "approvals"], "").await.json();
    assert_eq!(listed["approvals"][0]["args_complete"], false);
    assert!(listed["approvals"][0]["args"].is_null());
    let session = SESSION.to_string();
    let full = env
        .run(
            &["--json", "approvals", "--session", &session, "--full"],
            "",
        )
        .await
        .json();
    assert_eq!(full["approvals"][0]["args"], long_args());
    assert_eq!(full["next"], 6, "the next page of the session");
}

async fn writing(stored: bool) -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options {
        write: Some(stored),
        ..Options::default()
    })
    .await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

#[tokio::test(flavor = "multi_thread")]
async fn approvals_say_what_a_write_changes_and_full_prints_its_diff() {
    let (env, _fake) = writing(true).await;
    let text = env.run(&["approvals"], "").await;
    let note = "(adds 2 lines, removes 1; --full prints the change)";
    assert!(text.stdout.contains(note), "{text:?}");
    assert!(!text.stdout.contains("New aim"), "{text:?}");
    let full = env.run(&["approvals", "--full"], "").await;
    assert!(
        full.stdout.contains("(adds 2 lines, removes 1)"),
        "{full:?}"
    );
    for line in ["\n    -Old aim\n", "\n    +New aim\n", "\n    +[2JMore\n"] {
        assert!(full.stdout.contains(line), "missing {line:?}: {full:?}");
    }

    let listed = env.run(&["--json", "approvals"], "").await.json();
    let diff = &listed["approvals"][0]["proposed_diff"];
    assert_eq!(diff["insertions"], 2);
    assert_eq!(diff["files"][0]["path"], "notes.md");
    assert!(diff["blob"].is_string() && diff["text"].is_null());
    let full = env.run(&["--json", "approvals", "--full"], "").await.json();
    assert_eq!(full["approvals"][0]["proposed_diff"]["text"], PROPOSED);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_without_a_diff_says_why() {
    let (env, _fake) = writing(false).await;
    let text = env.run(&["approvals", "--full"], "").await;
    let note = "(the change is too large to compare)";
    assert!(text.stdout.contains(note), "{text:?}");
    let listed = env.run(&["--json", "approvals"], "").await.json();
    assert!(listed["approvals"][0]["proposed_diff"].is_null());
}

#[tokio::test(flavor = "multi_thread")]
async fn approve_with_remember_sends_the_parsed_rule() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let approval = APPROVAL.to_string();
    let approved = env
        .run(
            &[
                "--json",
                "approve",
                &session,
                &approval,
                "--remember",
                "run_command:run_process:argv=cargo test",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(approved["approval"], approval);
    assert_eq!(approved["outcome"], "approved");
    assert_eq!(
        approved["remember"],
        "run_command:run_process:argv=cargo test"
    );
    assert!(approved["by"]["device"].is_string(), "{approved}");
    let sent = fake.responses();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].decision, Decision::Approve);
    let rule = sent[0].remember.as_ref().unwrap();
    assert_eq!(rule.tool, "run_command");
    assert_eq!(
        RuleMatcher::from_open(&rule.matcher).unwrap(),
        Some(RuleMatcher::ArgvPrefix(vec![
            String::from("cargo"),
            String::from("test")
        ]))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deny_sends_the_reason() {
    let (env, fake) = paired().await;
    let denied = env
        .run(
            &[
                "deny",
                &SESSION.to_string(),
                &APPROVAL.to_string(),
                "--reason",
                "not now",
            ],
            "",
        )
        .await;
    assert_eq!(denied.code, 0, "{denied:?}");
    assert!(denied.stdout.starts_with("denied"), "{denied:?}");
    assert_eq!(
        fake.responses()[0].decision,
        Decision::Deny {
            reason: String::from("not now")
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_approve_says_how_and_by_whom_the_approval_was_resolved() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let late = LATE_APPROVAL.to_string();
    let text = env.run(&["approve", &session, &late], "").await;
    assert_eq!(text.code, 11, "{text:?}");
    let expected = format!("already resolved: denied by device {WINNER}");
    assert!(text.stderr.contains(&expected), "{text:?}");
    let json = env.run(&["--json", "approve", &session, &late], "").await;
    assert_eq!(json.code, 11, "{json:?}");
    let error = error_json(&json.stderr);
    assert_eq!(error["error"]["kind"], "approval_resolved");
    assert_eq!(error["error"]["exit_code"], 11);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_malformed_remember_rule_is_rejected_before_sending() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let approval = APPROVAL.to_string();
    for rule in [
        "run_command",
        "run_command:teleport",
        "run_command:run_process:argv=",
    ] {
        let run = env
            .run(
                &["--json", "approve", &session, &approval, "--remember", rule],
                "",
            )
            .await;
        assert_eq!(run.code, 2, "{rule}: {run:?}");
        let error = error_json(&run.stderr);
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("malformed --remember rule"),
            "{rule}: {run:?}"
        );
    }
    assert!(fake.responses().is_empty(), "nothing reached the master");
}

#[tokio::test(flavor = "multi_thread")]
async fn exec_enqueues_a_workspace_item() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let exec = env
        .run(
            &[
                "--json",
                "exec",
                &session,
                "--cwd",
                "crates",
                "--timeout-s",
                "30",
                "--",
                "cargo",
                "test",
                "--all",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(exec["item"]["kind"], "execute");
    assert_eq!(exec["item"]["lane"], "workspace");
    let sent = fake.workspace();
    let [execute] = &sent[..] else {
        panic!("{sent:?}");
    };
    assert_eq!(execute.argv, ["cargo", "test", "--all"]);
    assert_eq!(execute.cwd, "crates");
    assert_eq!(execute.timeout_s, 30);
}

#[tokio::test(flavor = "multi_thread")]
async fn exec_refuses_an_absolute_or_escaping_cwd_before_sending() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    for cwd in ["/etc", "../outside", "a/../../b"] {
        let run = env
            .run(&["exec", &session, "--cwd", cwd, "--", "ls"], "")
            .await;
        assert_eq!(run.code, 2, "{cwd}: {run:?}");
        assert!(run.stderr.contains("--cwd"), "{cwd}: {run:?}");
    }
    assert!(fake.workspace().is_empty(), "nothing reached the master");
}
