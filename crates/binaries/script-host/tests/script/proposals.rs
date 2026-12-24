//! Proposing a plan from a script.
use agent::ToolStatus;

use crate::support::{Engine, ok, run};

fn planning() -> Engine {
    let mut engine = Engine::new(|_, _| ok(""));
    engine.plan_mode = true;
    engine
}

#[tokio::test]
async fn a_plan_reaches_the_engine_whole() {
    let engine = planning();
    let code = "body = '# Goal\\n' + 'é' * 12000\nprint(propose_plan('Add retry', body))";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.printed(), "None\n");
    let plan = format!("# Goal\n{}", "é".repeat(12_000));
    let plans = engine.plans.lock().unwrap().clone();
    assert_eq!(plans, [("Add retry".to_owned(), plan)]);
}

#[tokio::test]
async fn an_oversized_title_still_reaches_the_engine() {
    let engine = planning();
    let outcome = run(&engine, "propose_plan('t' * 200000, 'p' * 200000)").await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.plans.lock().unwrap()[0].0.len(), 200_000);
}

#[tokio::test]
async fn another_mode_refuses_a_plan_and_says_why() {
    let engine = Engine::new(|_, _| ok(""));
    let outcome = run(&engine, "propose_plan('a', 'b')").await;
    assert!(matches!(outcome.status(), ToolStatus::Error { .. }));
    let why = "plans can be proposed only in \"Plan first\" mode";
    assert!(outcome.summary().contains(why), "{}", outcome.summary());
}

#[tokio::test]
async fn wrong_calls_are_taught_before_anything_runs() {
    for (code, hint) in [
        ("await propose_plan('a', 'b')", "without await"),
        ("propose_plan('a')", "plan"),
        ("propose_plan('a', 1)", "str"),
        ("propose_plan = 1", "use another name"),
    ] {
        let engine = planning();
        let outcome = run(&engine, code).await;
        assert!(
            matches!(outcome.status(), ToolStatus::Error { .. }),
            "{code}"
        );
        assert!(
            outcome.summary().contains(hint),
            "{code}: {}",
            outcome.summary()
        );
        assert!(engine.plans.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_value_the_checker_cannot_type_is_refused_as_it_runs() {
    let engine = planning();
    let code = "import json\ntry:\n    propose_plan('a', json.loads('1'))\nexcept TypeError as e:\n    print(e)";
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.printed(), "the plan must be a string\n");
    assert!(engine.plans.lock().unwrap().is_empty());
}
