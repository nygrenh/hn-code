//! Secrets reach the master but never stdout, stderr or the log file.

use crate::common::Env;
use crate::fake::FakeMaster;
use crate::fake::Options;

#[tokio::test(flavor = "multi_thread")]
async fn api_key_and_invite_code_never_reach_output_or_logs() {
    let fake = FakeMaster::start(Options::default()).await;
    let mut env = Env::new();
    let log = env.path().join("hn-code.log");
    env.set("HN_CODE_LOG", "trace");
    env.set("HN_CODE_LOG_FILE", log.to_str().unwrap());
    let paired = env.pair(&fake).await;
    let secret = "sk-very-secret-4242";
    let added = env
        .run(
            &[
                "profiles",
                "add",
                "p",
                "--provider",
                "openai",
                "--model",
                "gpt",
            ],
            &format!("{secret}\n"),
        )
        .await;
    assert_eq!(added.code, 0, "{added:?}");
    assert_eq!(fake.secrets(), [secret.as_bytes().to_vec()]);
    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(!logged.is_empty(), "trace logging is on");
    let code = "c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0";
    for text in [
        &added.stdout,
        &added.stderr,
        &paired.stdout,
        &paired.stderr,
        &logged,
    ] {
        assert!(!text.contains(secret), "API key leaked: {text}");
        assert!(!text.contains(code), "invite code leaked: {text}");
    }
}
