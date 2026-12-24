//! `hn-code servers ls|set`.

use protocol::QueueOrderCode;

use crate::common::Env;
use crate::fake::{FakeMaster, Options, Seen};

async fn paired() -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

fn changes(fake: &FakeMaster) -> Vec<protocol::ModelServerW> {
    fake.seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::SetServer(server) => Some(server),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn ls_shows_each_server_with_its_settings_and_profiles() {
    let (env, _fake) = paired().await;
    let text = env.run(&["servers", "ls"], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert_eq!(
        text.stdout,
        "http://localhost:1\n  One request at a time, finish one response first, first word within 30 minutes\n  used by default, routed\n"
    );
    let json = env.run(&["--json", "servers", "ls"], "").await.json();
    assert_eq!(json["server"], "http://localhost:1");
    assert_eq!(json["requests_at_once"], 1);
    assert_eq!(json["order"], "to_end");
    assert_eq!(json["first_token_secs"], 1_800);
    assert_eq!(json["profiles"], serde_json::json!(["default", "routed"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn set_changes_only_the_flags_given_and_takes_a_base_url() {
    let (env, fake) = paired().await;
    let set = env
        .run(
            &[
                "--json",
                "servers",
                "set",
                "http://127.0.0.1:1/v1",
                "--requests-at-once",
                "3",
                "--order",
                "take-turns",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(set["requests_at_once"], 3);
    assert_eq!(set["order"], "take_turns");
    assert_eq!(set["first_token_secs"], 1_800);
    let open = env
        .run(
            &[
                "--json",
                "servers",
                "set",
                "http://localhost:1",
                "--no-limit",
                "--first-token",
                "90",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(open["requests_at_once"], serde_json::Value::Null);
    let sent = changes(&fake);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].settings.order, QueueOrderCode::TAKE_TURNS);
    assert_eq!(sent[1].settings.first_token_secs, 90);
}

#[tokio::test(flavor = "multi_thread")]
async fn set_refuses_no_flags_an_unknown_server_and_zero_before_changing_anything() {
    let (env, fake) = paired().await;
    for (args, reason) in [
        (vec!["http://localhost:1"], "nothing to change"),
        (
            vec!["http://localhost:2", "--no-limit"],
            "no model profile uses this server",
        ),
        (
            vec!["http://localhost:1", "--requests-at-once", "0"],
            "--requests-at-once",
        ),
        (vec!["localhost", "--no-limit"], "scheme"),
    ] {
        let args: Vec<_> = ["servers", "set"].into_iter().chain(args).collect();
        let refused = env.run(&args, "").await;
        assert_ne!(refused.code, 0, "{refused:?}");
        assert!(refused.stderr.contains(reason), "{reason}: {refused:?}");
    }
    assert!(changes(&fake).is_empty());
}
