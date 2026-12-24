//! `sessions summarise|summary|undo-summary|redo-summary`.

use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::script::SESSION;
use crate::summaries_script::{REFUSAL, TEXT, Writes};

const KEY: &str = "0f8e2a3c-5b6d-4e7f-8a9b-0c1d2e3f4a5b";

async fn paired(writes: Writes) -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options {
        summaries: Some(writes),
        ..Options::default()
    })
    .await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_summary_is_written_shown_undone_and_used_again() {
    let (env, fake) = paired(Writes::Summary).await;
    let session = SESSION.to_string();
    let none = env.run(&["sessions", "summary", &session], "").await;
    assert_eq!((none.code, none.stdout.as_str()), (0, ""), "{none:?}");
    assert!(none.stderr.contains("no summary"), "{none:?}");
    let undo = ["sessions", "undo-summary", &session];
    let early = env.run(&undo, "").await;
    assert_eq!(early.code, 5, "{early:?}");
    assert!(early.stderr.contains("no summary to undo"), "{early:?}");

    let args = ["sessions", "summarise", &session, "--focus", " parser "];
    let made = env.run(&args, "").await;
    assert_eq!(made.code, 0, "{made:?}");
    let title = "Earlier messages summarised by gpt\n";
    assert!(made.stdout.starts_with(title), "{made:?}");
    assert!(made.stdout.contains("cost $0.03"), "{made:?}");
    assert_eq!(fake.summary_focus(), [Some(String::from("parser"))]);

    let shown = env.run(&["sessions", "summary", &session], "").await;
    assert!(shown.stdout.contains(TEXT), "{shown:?}");
    assert!(
        shown.stdout.contains("Written by the model gpt"),
        "{shown:?}"
    );
    assert!(shown.stdout.contains("Kept word for word:"), "{shown:?}");

    let undone = env.run(&undo, "").await;
    assert_eq!(undone.code, 0, "{undone:?}");
    assert!(undone.stdout.contains("older messages again"), "{undone:?}");
    let json = ["--json", "sessions", "summary", &session];
    let root = env.run(&json, "").await.json();
    assert_eq!(root["root"]["standing"], "undone");
    assert_eq!(root["root"]["text"], TEXT);
    let again = env.run(&["sessions", "redo-summary", &session], "").await;
    assert_eq!(again.code, 0, "{again:?}");
    let root = env.run(&json, "").await.json();
    assert_eq!(root["root"]["standing"], "in_use");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_and_a_failure_say_why_and_end_differently() {
    let (env, _fake) = paired(Writes::Nothing).await;
    let session = SESSION.to_string();
    let args = ["sessions", "summarise", &session];
    let refused = env.run(&args, "").await;
    assert_eq!(
        (refused.code, refused.stdout.as_str()),
        (5, ""),
        "{refused:?}"
    );
    assert!(refused.stderr.contains(REFUSAL), "{refused:?}");

    let (env, _fake) = paired(Writes::Failure).await;
    let failed = env.run(&args, "").await;
    assert_eq!(failed.code, 8, "{failed:?}");
    assert!(failed.stdout.contains("Nothing was removed."), "{failed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_key_tells_the_same_summary_again() {
    let (env, _fake) = paired(Writes::Summary).await;
    let session = SESSION.to_string();
    let args = [
        "--json",
        "--idempotency-key",
        KEY,
        "sessions",
        "summarise",
        &session,
    ];
    let first = env.run(&args, "").await.json();
    assert_eq!(first["run"]["state"], "written");
    assert_eq!(first["session_cost_usd"], "0.03");
    assert_eq!(first["replayed"], false);
    let second = env.run(&args, "").await.json();
    assert_eq!(second["run"], first["run"]);
    assert_eq!(second["replayed"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_focus_that_is_too_long_is_not_sent() {
    let (env, fake) = paired(Writes::Summary).await;
    let session = SESSION.to_string();
    let focus = "x".repeat(3_000);
    let run = env
        .run(&["sessions", "summarise", &session, "--focus", &focus], "")
        .await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(fake.summary_focus().is_empty());
}
