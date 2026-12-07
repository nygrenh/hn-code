//! Which masters an invocation connects, and how fast an offline one fails.

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::script::SESSION;

/// Far below `HN_CODE_TIMEOUT` in these tests: a failed attempt must not wait it out.
const FAST: Duration = Duration::from_secs(8);

#[tokio::test(flavor = "multi_thread")]
async fn with_master_only_that_master_connects() {
    let up = FakeMaster::start(Options::default()).await;
    let other = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair_as(&up, "up").await;
    env.pair_as(&other, "other").await;

    let before = other.accepted();
    let focused = env
        .run(&["--json", "--master", "up", "projects", "ls"], "")
        .await;
    assert_eq!(focused.code, 0, "{focused:?}");
    assert_eq!(other.accepted(), before, "--master up left other alone");

    let removed = env.run(&["--json", "masters", "rm", "up"], "").await;
    assert_eq!(removed.code, 0, "{removed:?}");
    assert_eq!(
        other.accepted(),
        before,
        "masters rm connects only its master"
    );

    // Without --master every auto-connect master connects.
    let all = env.run(&["--json", "sessions", "ls"], "").await;
    assert_eq!(all.code, 0, "{all:?}");
    assert!(other.accepted() > before, "{all:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unmatched_master_connects_nothing_and_is_a_usage_error() {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    let before = fake.accepted();
    let run = env.run(&["--master", "nope", "projects", "ls"], "").await;
    assert_eq!(run.code, 2, "{run:?}");
    assert_eq!(fake.accepted(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offline_master_without_a_usable_cache_fails_fast_as_unreachable() {
    let fake = FakeMaster::start(Options::default()).await;
    let mut env = Env::new();
    env.pair(&fake).await;
    drop(fake);
    env.set("HN_CODE_TIMEOUT", "25");
    let session = SESSION.to_string();
    for args in [
        &["--json", "projects", "ls"][..],
        &["--json", "send", "--session", &session, "hi"][..],
    ] {
        let started = Instant::now();
        let run = env.run(args, "").await;
        let took = started.elapsed();
        assert!(took < FAST, "{args:?} took {took:?}");
        assert_eq!(run.code, 4, "{run:?}");
        let error: Value = serde_json::from_str(run.stderr.lines().last().unwrap()).unwrap();
        assert_eq!(error["error"]["kind"], "unreachable", "{run:?}");
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("\"fake\""), "names the master: {message}");
        assert!(
            message.contains("ws://127.0.0.1:"),
            "names the address: {message}"
        );
        assert!(
            message.contains("hn-code master start"),
            "says what to do: {message}"
        );
    }
}
