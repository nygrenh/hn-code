//! `--idempotency-key`: a rerun replays, a reuse for another change conflicts,
//! and a bad or misplaced key is a usage error.

use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::script::{ITEM, SESSION};

const KEY: &str = "0f8e2a3c-5b6d-4e7f-8a9b-0c1d2e3f4a5b";

async fn paired() -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

#[tokio::test(flavor = "multi_thread")]
async fn same_key_twice_replays_the_original_result_with_the_same_exit() {
    let (env, fake) = paired().await;
    let session = SESSION.to_string();
    let args = [
        "--json",
        "--idempotency-key",
        KEY,
        "send",
        "--session",
        &session,
        "hello",
    ];
    let first = env.run(&args, "").await.json();
    let second = env.run(&args, "").await.json();
    assert_eq!(first["item"], second["item"]);
    assert_eq!(first["item"]["id"], ITEM.to_string());
    assert_eq!(first["replayed"], false);
    assert_eq!(second["replayed"], true);
    let sent: Vec<String> = fake.keys().iter().map(ToString::to_string).collect();
    assert_eq!(sent, [KEY, KEY]);

    let plain = [
        "--idempotency-key",
        KEY,
        "send",
        "--session",
        &session,
        "hello",
    ];
    let replay = env.run(&plain, "").await;
    assert_eq!(replay.code, 0, "{replay:?}");
    assert_eq!(replay.stdout.trim(), format!("queued {ITEM}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn same_key_for_a_different_command_exits_with_conflict() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let send = |text: &'static str| {
        [
            "--json",
            "--idempotency-key",
            KEY,
            "send",
            "--session",
            &session,
            text,
        ]
    };
    assert_eq!(env.run(&send("hello"), "").await.code, 0);
    let other = env.run(&send("something else"), "").await;
    assert_eq!(other.code, 12, "{other:?}");
    assert!(other.stdout.is_empty(), "{other:?}");
    assert!(
        other.stderr.contains("idempotency key was already used"),
        "{other:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn malformed_or_non_v4_key_is_a_usage_error() {
    let env = Env::new();
    let session = SESSION.to_string();
    for key in [
        "not-a-key",
        "0F8E2A3C-5B6D-4E7F-8A9B-0C1D2E3F4A5B",
        "0f8e2a3c-5b6d-1e7f-8a9b-0c1d2e3f4a5b",
    ] {
        let run = env
            .run(
                &[
                    "--idempotency-key",
                    key,
                    "send",
                    "--session",
                    &session,
                    "hi",
                ],
                "",
            )
            .await;
        assert_eq!(run.code, 2, "{key}: {run:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn key_on_a_read_only_command_is_a_usage_error() {
    let (env, fake) = paired().await;
    let run = env
        .run(&["--idempotency-key", KEY, "sessions", "ls"], "")
        .await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(run.stderr.contains("--idempotency-key"), "{run:?}");
    assert!(fake.keys().is_empty());
}
