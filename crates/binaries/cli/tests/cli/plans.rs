//! `plans show|accept|reject` and `sessions context`.

use protocol::{PlanAnswerW, PlanStart};

use crate::common::Env;
use crate::fake::{FakeMaster, Options};
use crate::plans_script::{BODY, PLAN, Stage};
use crate::script::{SESSION, STOP_ITEM, TURN};

const KEY: &str = "0f8e2a3c-5b6d-4e7f-8a9b-0c1d2e3f4a5b";

async fn paired(stage: Stage) -> (Env, FakeMaster) {
    let fake = FakeMaster::start(Options {
        plan: Some(stage),
        ..Options::default()
    })
    .await;
    let env = Env::new();
    env.pair(&fake).await;
    (env, fake)
}

async fn json(env: &Env, args: &[&str]) -> serde_json::Value {
    let mut all = vec!["--json"];
    all.extend(args);
    env.run(&all, "").await.json()
}

#[tokio::test(flavor = "multi_thread")]
async fn show_prints_the_plan_with_its_id_and_state() {
    let (env, _fake) = paired(Stage::Waiting).await;
    let session = SESSION.to_string();
    let run = env.run(&["plans", "show", "--session", &session], "").await;
    assert_eq!(run.code, 0, "{run:?}");
    let expected = format!("{PLAN}  Plan ready for you\nPlan: Add retry\n\n{BODY}\n");
    assert_eq!(run.stdout, expected);
    let shown = json(&env, &["plans", "show", "--session", &session]).await;
    let plan = &shown["plan"];
    assert_eq!(plan["id"], PLAN.to_string());
    assert_eq!(plan["state"], "proposed");
    assert_eq!(plan["can_answer_now"], true);
    assert_eq!(plan["turn"], TURN.to_string());
    assert_eq!(plan["version"], 1);
    assert_eq!(plan["body"], BODY);
    assert!(plan["decision"].is_null());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_without_a_plan_says_so() {
    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    let session = SESSION.to_string();
    let args = ["plans", "show", "--session", &session];
    let run = env.run(&args, "").await;
    assert_eq!((run.code, run.stdout.as_str()), (0, ""), "{run:?}");
    assert!(run.stderr.contains("no plan in this conversation"));
    assert!(json(&env, &args).await["plan"].is_null());
    let id = PLAN.to_string();
    let run = env
        .run(&["plans", "reject", "--session", &session, &id], "")
        .await;
    assert_eq!(run.code, 5, "{run:?}");
    assert!(run.stderr.contains("no such plan"), "{run:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn accept_needs_a_start_and_sends_it_with_the_note() {
    let (env, fake) = paired(Stage::Waiting).await;
    let (session, id) = (SESSION.to_string(), PLAN.to_string());
    let base = ["plans", "accept", "--session", &session, &id];
    let missing = env.run(&base, "").await;
    assert_eq!(missing.code, 2, "{missing:?}");
    assert!(missing.stderr.contains("--start"), "{missing:?}");
    assert!(fake.plan_answers().is_empty());

    let mut here = base.to_vec();
    here.extend(["--start", "here"]);
    let run = env.run(&here, "").await;
    assert_eq!(run.stdout, "Plan accepted. Started here.\n", "{run:?}");
    let mut fresh = base.to_vec();
    fresh.extend(["--start", "fresh", "--note", " Keep the API. "]);
    let accepted = json(&env, &fresh).await;
    assert_eq!(accepted["plan"], id);
    assert_eq!(accepted["decision"]["answer"], "accepted");
    assert_eq!(accepted["decision"]["start"], "fresh");
    assert_eq!(accepted["decision"]["item"], STOP_ITEM.to_string());
    assert_eq!(accepted["replayed"], false);

    let sent: Vec<_> = fake.plan_answers();
    assert!(sent.iter().all(|it| it.expected_leaf == TURN));
    let answers: Vec<_> = sent.into_iter().map(|it| it.answer).collect();
    assert_eq!(
        answers,
        [
            PlanAnswerW::Accept {
                start: PlanStart::CONTINUE,
                note: None
            },
            PlanAnswerW::Accept {
                start: PlanStart::FRESH,
                note: Some(String::from("Keep the API.")),
            },
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_plan_can_still_be_accepted() {
    let (env, _fake) = paired(Stage::Waiting).await;
    let (session, id) = (SESSION.to_string(), PLAN.to_string());
    let args = [
        "--idempotency-key",
        KEY,
        "plans",
        "reject",
        "--session",
        &session,
        &id,
    ];
    let run = env.run(&args, "").await;
    assert_eq!(
        run.stdout, "Plan put aside. You can still accept it.\n",
        "{run:?}"
    );
    let again = json(&env, &args).await;
    assert_eq!(again["decision"]["answer"], "rejected");
    assert_eq!(again["replayed"], true);

    let (env, _fake) = paired(Stage::Aside).await;
    let shown = json(&env, &["plans", "show", "--session", &session]).await;
    assert_eq!(shown["plan"]["state"], "rejected");
    assert_eq!(shown["plan"]["can_answer_now"], false);
    assert_eq!(shown["plan"]["decision"]["answer"], "rejected");
    let accept = [
        "plans",
        "accept",
        "--session",
        &session,
        &id,
        "--start",
        "here",
    ];
    assert_eq!(env.run(&accept, "").await.code, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_a_race_says_who_won_and_exits_with_conflict() {
    let (env, _fake) = paired(Stage::Raced).await;
    let (session, id) = (SESSION.to_string(), PLAN.to_string());
    let run = env
        .run(&["plans", "reject", "--session", &session, &id], "")
        .await;
    assert_eq!(run.code, 12, "{run:?}");
    assert!(
        run.stderr.contains(
            "Already accepted on another device. That answer counts. Yours changed nothing."
        ),
        "{run:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn follow_prints_the_plan_and_how_to_answer_it() {
    let (env, _fake) = paired(Stage::Waiting).await;
    let session = SESSION.to_string();
    let follow = ["follow", "--session", &session, "--replay-only"];
    let mut args = vec!["--json"];
    args.extend(follow);
    let records = env.run(&args, "").await.ndjson();
    let last = records.last().unwrap();
    assert_eq!(last["type"], "plan");
    assert_eq!(last["plan"]["id"], PLAN.to_string());
    assert!(records[0]["plan"].is_null(), "{records:?}");
    let text = env.run(&follow, "").await;
    assert!(text.stdout.contains(BODY), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn context_shows_what_uses_the_space() {
    let (env, _fake) = paired(Stage::Waiting).await;
    let session = SESSION.to_string();
    let run = env.run(&["sessions", "context", &session], "").await;
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout.starts_with("Model's space: 41% used\n["),
        "{run:?}"
    );
    assert!(run.stdout.contains("about 53k of 128k tokens (41%)"));
    assert!(!run.stdout.to_lowercase().contains("summar"), "{run:?}");
    let context = json(&env, &["sessions", "context", &session]).await;
    let context = &context["context"];
    assert_eq!(context["used_tokens"], 53_000);
    assert_eq!(context["window"]["tokens"], 128_000);
    assert_eq!(context["window"]["used_percent"], 41);
    assert_eq!(context["level"], "plenty");
    assert_eq!(context["cached_tokens"], 47_000);

    let fake = FakeMaster::start(Options::default()).await;
    let env = Env::new();
    env.pair(&fake).await;
    let run = env.run(&["sessions", "context", &session], "").await;
    assert_eq!(run.stdout, "How much space is used is not known yet\n");
    assert!(json(&env, &["sessions", "context", &session]).await["context"].is_null());
}
