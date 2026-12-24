//! `scripts` and `calls`: pages, continuation and complete sources.

use crate::calls_script::{script_id, source};
use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::script::SESSION;

async fn paired() -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options {
        scripts: true,
        ..Options::default()
    })
    .await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

#[tokio::test(flavor = "multi_thread")]
async fn scripts_lists_the_latest_turn_by_page_and_marks_what_is_cut() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let text = env.run(&["scripts", "--session", &session], "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(text.stdout.contains("Script 0"), "{text:?}");
    assert!(!text.stdout.contains("# end 0"), "titles only: {text:?}");
    let files = "read 3 files, made 1 change in the scratch folder)";
    assert!(text.stdout.contains(files), "{text:?}");
    assert!(text.stdout.contains("--full prints it all"), "{text:?}");
    assert!(text.stderr.contains("continue with --after 5"), "{text:?}");
    let listed = env
        .run(&["--json", "scripts", "--session", &session], "")
        .await
        .json();
    assert_eq!(listed["scripts"][0]["tool_call"], script_id(0).to_string());
    assert_eq!(listed["scripts"][0]["source"], source(0));
    assert_eq!(listed["scripts"][0]["files"]["read"], 3);
    assert_eq!(listed["scripts"][0]["files"]["scratch_changes"], 1);
    assert!(listed["scripts"][1]["files"].is_null());
    assert_eq!(listed["scripts"][1]["args_complete"], false);
    assert!(
        listed["scripts"][1]["source"].is_null(),
        "never a cut source"
    );
    assert_eq!(listed["next"], 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn full_reads_each_long_source_by_its_call() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let base = ["--json", "scripts", "--session", &session, "--full"];
    let first = env.run(&base, "").await.json();
    assert_eq!(first["scripts"][1]["source"], source(1));
    let mut rest = base.to_vec();
    rest.extend(["--after", "5"]);
    let rest = env.run(&rest, "").await.json();
    assert_eq!(rest["scripts"].as_array().unwrap().len(), 1);
    assert_eq!(rest["scripts"][0]["source"], source(2));
    assert!(rest["next"].is_null());
    let past = env
        .run(&["scripts", "--session", &session, "--after", "900"], "")
        .await;
    assert!(past.stdout.contains("no scripts"), "{past:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_lists_a_page_and_continues_from_a_call() {
    let (env, _fake) = paired().await;
    let session = SESSION.to_string();
    let script = script_id(0).to_string();
    let base = ["calls", "--session", &session, &script];
    let text = env.run(&base, "").await;
    assert_eq!(text.code, 0, "{text:?}");
    assert!(text.stdout.contains("src/file_0.rs"), "{text:?}");
    assert!(!text.stdout.contains("src/file_2.rs"), "{text:?}");
    assert!(text.stderr.contains("continue with --from 3"), "{text:?}");
    let last = env
        .run(
            &[
                "--json",
                "calls",
                "--session",
                &session,
                &script,
                "--from",
                "5",
            ],
            "",
        )
        .await
        .json();
    assert_eq!(last["calls"].as_array().unwrap().len(), 1);
    assert_eq!(last["calls"][0]["ordinal"], 4);
    assert_eq!(last["total"], 5);
    assert!(last["next"].is_null());
    let past = env
        .run(
            &["calls", "--session", &session, &script, "--from", "6"],
            "",
        )
        .await;
    assert!(past.stdout.contains("no calls"), "{past:?}");
}
