//! `hn-code projects rename`, `archive` and `unarchive` against the fake master.

use crate::common::Env;
use crate::fake::{FakeMaster, Options, Seen};
use crate::script::{ARCHIVED_PROJECT, IDLE_PROJECT, PROJECT};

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
async fn rename_sends_the_listed_revision_and_prints_the_project() {
    let (env, fake) = paired().await;
    let renamed = env
        .run(
            &[
                "--json",
                "projects",
                "rename",
                &PROJECT.to_string(),
                "better",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(renamed["project"]["name"], "better");
    assert_eq!(renamed["project"]["revision"], 2);
    assert_eq!(renamed["replayed"], false);
    let text = env
        .run(&["projects", "rename", &PROJECT.to_string(), "plain"], "")
        .await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(text.stdout.starts_with("renamed "), "{text:?}");
    assert_eq!(
        fake.seen(),
        [
            Seen::UpdateProject {
                expected: 1,
                name: Some(String::from("better"))
            },
            Seen::UpdateProject {
                expected: 1,
                name: Some(String::from("plain"))
            },
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_refuses_an_empty_name_or_an_unknown_project_before_sending() {
    let (env, fake) = paired().await;
    let empty = env
        .run(&["projects", "rename", &PROJECT.to_string(), "  "], "")
        .await;
    assert_eq!(empty.code, 2, "{empty:?}");
    let unknown = env
        .run(
            &[
                "--json",
                "projects",
                "rename",
                &IDLE_PROJECT.to_string(),
                "x",
            ],
            "",
        )
        .await;
    assert_eq!(unknown.code, 2, "{unknown:?}");
    assert_eq!(error_json(&unknown.stderr)["error"]["kind"], "usage");
    assert!(fake.seen().is_empty(), "nothing reached the master");
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_prints_the_archived_project_and_a_live_session_is_a_conflict() {
    let (env, fake) = paired().await;
    let archived = env
        .run(
            &["--json", "projects", "archive", &IDLE_PROJECT.to_string()],
            "",
        )
        .await
        .json();
    assert_eq!(archived["project"]["id"], IDLE_PROJECT.to_string());
    assert_eq!(archived["project"]["archived"], true);
    let refused = env
        .run(&["--json", "projects", "archive", &PROJECT.to_string()], "")
        .await;
    assert_eq!(refused.code, 12, "{refused:?}");
    let error = error_json(&refused.stderr);
    assert_eq!(error["error"]["kind"], "conflict");
    assert_eq!(
        fake.seen(),
        [
            Seen::ArchiveProject(IDLE_PROJECT),
            Seen::ArchiveProject(PROJECT)
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unarchive_sends_the_listed_revision_and_prints_the_project() {
    let (env, fake) = paired().await;
    let json = env
        .run(
            &[
                "--json",
                "projects",
                "unarchive",
                &ARCHIVED_PROJECT.to_string(),
            ],
            "",
        )
        .await
        .json();
    assert_eq!(json["project"]["id"], ARCHIVED_PROJECT.to_string());
    assert_eq!(json["project"]["archived"], false);
    assert_eq!(json["project"]["revision"], 4);
    let text = env
        .run(
            &["projects", "unarchive", &ARCHIVED_PROJECT.to_string()],
            "",
        )
        .await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(text.stdout.starts_with("unarchived "), "{text:?}");
    assert_eq!(
        fake.seen(),
        [
            Seen::UnarchiveProject {
                project: ARCHIVED_PROJECT,
                expected: 3
            },
            Seen::UnarchiveProject {
                project: ARCHIVED_PROJECT,
                expected: 3
            },
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unarchiving_a_project_that_is_not_archived_is_a_conflict_with_the_project_hint() {
    let (env, fake) = paired().await;
    let refused = env
        .run(
            &["--json", "projects", "unarchive", &PROJECT.to_string()],
            "",
        )
        .await;
    assert_eq!(refused.code, 12, "{refused:?}");
    let error = error_json(&refused.stderr);
    assert_eq!(error["error"]["kind"], "conflict");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("the project changed and is at revision 1; rerun"),
        "{message}"
    );
    assert!(!message.contains("--rebase"), "{message}");
    assert_eq!(
        fake.seen(),
        [Seen::UnarchiveProject {
            project: PROJECT,
            expected: 1
        }]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unarchive_refuses_an_unknown_project_before_sending() {
    let (env, fake) = paired().await;
    let unknown = env
        .run(
            &["--json", "projects", "unarchive", &IDLE_PROJECT.to_string()],
            "",
        )
        .await;
    assert_eq!(unknown.code, 2, "{unknown:?}");
    assert_eq!(error_json(&unknown.stderr)["error"]["kind"], "usage");
    assert!(fake.seen().is_empty(), "nothing reached the master");
}

#[tokio::test(flavor = "multi_thread")]
async fn add_checks_a_local_path_before_contacting_the_master() {
    let (env, fake) = paired().await;
    let before = fake.accepted();
    let missing = env.path().join("missing");
    let run = env
        .run(&["projects", "add", "x", missing.to_str().unwrap()], "")
        .await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stderr.contains("does not exist"), "{run:?}");
    let plain = env.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let run = env
        .run(&["projects", "add", "x", plain.to_str().unwrap()], "")
        .await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stderr.contains("not a git repository"), "{run:?}");
    assert_eq!(fake.accepted(), before, "the master was not contacted");
}
