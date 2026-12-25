//! `sessions summary-choice show|answer`, and commands that meet the question.

use crate::choices_script::{CHOICE, Stage};
use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::script::SESSION;

const KEY: &str = "0f8e2a3c-5b6d-4e7f-8a9b-0c1d2e3f4a5b";

async fn paired(stage: Stage) -> (Env, FakeMaster, String) {
    let fake = FakeMaster::start(Options {
        choice: Some(stage),
        ..Options::default()
    })
    .await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake, SESSION.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn show_prints_what_each_answer_means_and_how_to_give_it() {
    let (env, _fake, session) = paired(Stage::Waiting).await;
    let args = ["sessions", "summary-choice", "show", &session];
    let shown = env.run(&args, "").await;
    assert_eq!(shown.code, 0, "{shown:?}");
    for wanted in [
        "This conversation does not fit small",
        "It is about 210k tokens. This model can read 28k.",
        "Which model should write the summary?",
        "- large (previous model)\n  Sends about 210k tokens to openrouter.ai.",
        "Costs up to about $0.63, less if",
        "- small (new model)\n  Sends the conversation in about 9 parts to localhost:8080",
        "There is no provider charge.",
        "Your message is waiting and has not been sent.",
        "old|new|instead`",
        "queue cancel",
    ] {
        assert!(shown.stdout.contains(wanted), "{wanted}: {shown:?}");
    }
    let json = [&["--json"][..], &args].concat();
    let choice = &env.run(&json, "").await.json()["choice"];
    assert_eq!(choice["id"], CHOICE.to_string());
    assert_eq!(choice["state"], "waiting");
    assert_eq!(choice["old"]["now"]["max_cost_usd"], "0.63");
    assert_eq!(choice["old"]["now"]["charge"], "up_to");
    assert_eq!(choice["new"]["now"]["charge"], "none");
    assert_eq!(
        choice["new"]["now"]["max_cost_usd"],
        serde_json::Value::Null
    );
    assert_eq!(choice["new"]["now"]["requests"], 9);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_is_taken_and_the_same_key_tells_it_again() {
    let (env, _fake, session) = paired(Stage::Waiting).await;
    let answer = |writer| ["sessions", "summary-choice", "answer", &session, writer];
    let said = env.run(&answer("new"), "").await;
    assert_eq!(
        (said.code, said.stdout.as_str()),
        (0, "small writes the summary\n"),
        "{said:?}"
    );
    let keyed = [&["--json", "--idempotency-key", KEY][..], &answer("old")].concat();
    let first = env.run(&keyed, "").await.json();
    assert_eq!(
        (&first["answer"], &first["replayed"]),
        (&"old".into(), &false.into())
    );
    let second = env.run(&keyed, "").await.json();
    assert_eq!(second["replayed"], true);
    let neither = env.run(&answer("both"), "").await;
    assert_eq!(neither.code, 2, "{neither:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_cannot_count_says_why() {
    let (env, _fake, session) = paired(Stage::KeyMissing).await;
    let answer = |writer| ["sessions", "summary-choice", "answer", &session, writer];
    let missing = env.run(&answer("old"), "").await;
    assert_eq!(missing.code, 5, "{missing:?}");
    let why = "large cannot be used: its API key is missing.";
    assert!(missing.stderr.contains(why), "{missing:?}");

    let (env, _fake, _) = paired(Stage::Raced).await;
    let late = env.run(&answer("old"), "").await;
    assert_eq!(late.code, 12, "{late:?}");
    assert!(late.stderr.contains("Already answered on "), "{late:?}");
    assert!(late.stderr.contains("small writes the summary"), "{late:?}");
}

fn instead(session: &str) -> [&str; 5] {
    ["sessions", "summary-choice", "answer", session, "instead"]
}

#[tokio::test(flavor = "multi_thread")]
async fn the_previous_model_can_answer_the_message_instead() {
    let (env, _fake, session) = paired(Stage::Waiting).await;
    let said = env.run(&instead(&session), "").await;
    assert_eq!(
        (said.code, said.stdout.as_str()),
        (0, "large answers this message\n"),
        "{said:?}"
    );
    let json = env
        .run(&[&["--json"][..], &instead(&session)].concat(), "")
        .await;
    let json = json.json();
    assert_eq!(
        (&json["answer"], &json["replayed"]),
        (&"instead".into(), &false.into())
    );
    assert_eq!(json["choice"], CHOICE.to_string());

    for (stage, code, why) in [
        (
            Stage::KeyMissing,
            5,
            "large cannot be used: its API key is missing.",
        ),
        (
            Stage::Request,
            5,
            "a request for a summary waits, not a message",
        ),
        (Stage::Raced, 12, "small writes the summary"),
        (Stage::Settled, 12, "large writes the summary"),
    ] {
        let (env, _fake, session) = paired(stage).await;
        let refused = env.run(&instead(&session), "").await;
        assert_eq!(refused.code, code, "{stage:?}: {refused:?}");
        assert!(refused.stderr.contains(why), "{stage:?}: {refused:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_command_prints_the_question_and_exits_with_its_own_code() {
    let (env, _fake, session) = paired(Stage::Waiting).await;
    let send = ["send", "--session", &session, "go on", "--wait"];
    let summarise = ["sessions", "summarise", &session];
    for args in [&send[..], &summarise] {
        let run = env.run(args, "").await;
        assert_eq!(run.code, 14, "{run:?}");
        let question = run.stdout.matches("Which model should write").count();
        assert_eq!(question, 1, "{run:?}");
        assert!(run.stdout.contains("Your message is waiting"), "{run:?}");
        let run = env.run(&[&["--json"][..], args].concat(), "").await;
        assert_eq!(run.code, 14, "{run:?}");
        let value: serde_json::Value = serde_json::from_str(run.stdout.trim()).unwrap();
        assert_eq!(value["summary_choice"]["state"], "waiting");
        assert_eq!(value["item"]["state"], "queued");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_answered_meanwhile_does_not_end_the_wait() {
    let (env, _fake, session) = paired(Stage::Settled).await;
    let run = env.run(&["sessions", "summarise", &session], "").await;
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout.starts_with("Earlier messages summarised by gpt"),
        "{run:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn follow_tells_that_a_question_waits() {
    let (env, _fake, session) = paired(Stage::Waiting).await;
    let args = ["--json", "follow", "--session", &session];
    let asked = |records: &[serde_json::Value]| {
        records
            .iter()
            .any(|record| record["type"] == "summary_choice")
    };
    let records = env.run_until(&args, asked).await;
    let last = records.last().unwrap();
    assert_eq!(last["choice"]["state"], "waiting");
    assert_eq!(last["choice"]["old"]["now"], serde_json::Value::Null);
}
