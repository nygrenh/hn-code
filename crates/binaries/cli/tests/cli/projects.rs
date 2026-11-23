//! `tau projects rename` and `tau projects archive` against the fake master.

use crate::common::Env;
use crate::fake::{FakeMaster, Options, Seen};
use crate::script::{IDLE_PROJECT, PROJECT};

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
