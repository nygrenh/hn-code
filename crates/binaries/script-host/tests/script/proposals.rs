//! Proposing a plan from a script.
use agent::ToolStatus;

use crate::{
    files::world::{Node, World, text},
    support::{Engine, MAX_PLAN, ok, run},
};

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
        ("propose_plan('a', open('p'))", "str | Path"),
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
    assert_eq!(
        engine.printed(),
        "the plan must be a string or a Path in SCRATCH\n"
    );
    assert!(engine.plans.lock().unwrap().is_empty());
}

/// An engine that plans over a project file `a.md` and these scratch files.
fn drafting(scratch: &[(&str, Node)]) -> Engine {
    let mut nodes = vec![("a.md".to_owned(), text("project"))];
    for (name, node) in scratch {
        nodes.push((format!("/data/scratch/{name}"), node.clone()));
    }
    let nodes: Vec<_> = nodes
        .iter()
        .map(|(path, node)| (path.as_str(), node.clone()))
        .collect();
    planning().with_files(World::new(&nodes).scratch_only())
}

#[tokio::test]
async fn a_drafted_file_is_proposed_with_the_text_it_has_then() {
    let engine = drafting(&[]);
    let code = r##"
plan = SCRATCH / "plan.md"
plan.write_text("# Goal\nRetry é")
print(propose_plan("Add retry", plan))
written = plan.write_text("later")
"##;
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.printed(), "None\n");
    let plans = engine.plans.lock().unwrap().clone();
    assert_eq!(
        plans,
        [("Add retry".to_owned(), "# Goal\nRetry é".to_owned())]
    );
}

#[tokio::test]
async fn a_file_that_cannot_be_a_plan_says_why() {
    let engine = drafting(&[
        ("large.md", text(&"é".repeat(MAX_PLAN / 2 + 1))),
        ("full.md", text(&"p".repeat(MAX_PLAN))),
        ("raw.md", Node::File(vec![0xFF])),
        ("d/x", text("")),
        ("plan.md", text("the plan")),
    ]);
    for (plan, why) in [
        (
            "SCRATCH / 'none.md'",
            "'/data/scratch/none.md' does not exist",
        ),
        (
            "SCRATCH / 'raw.md'",
            "'/data/scratch/raw.md' is not UTF-8 text",
        ),
        (
            "SCRATCH / 'large.md'",
            "the plan is 24578 bytes and the limit is 24576; shorten it",
        ),
        (
            "SCRATCH / 'd'",
            "'/data/scratch/d' is a folder; pass a file",
        ),
        (
            "Path('a.md')",
            "'a.md' is in the project; write the plan in SCRATCH, or pass its text",
        ),
        (
            "str(SCRATCH / 'plan.md')",
            "the plan is only a path; pass a Path to propose the file",
        ),
    ] {
        let code = format!(
            "from pathlib import Path\ntry:\n    propose_plan('a', {plan})\n\
             except ValueError as error:\n    print(error)"
        );
        let outcome = run(&engine, &code).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
        let said = std::mem::take(&mut *engine.output.lock().unwrap());
        assert_eq!(said, format!("{why}\n"), "{plan}");
    }
    for plan in ["Path('/etc/passwd')", "Path('../x')", "SCRATCH / '../x'"] {
        let code = format!("from pathlib import Path\npropose_plan('a', {plan})");
        let outcome = run(&engine, &code).await;
        let summary = outcome.summary();
        assert!(summary.contains("outside"), "{plan}: {summary}");
    }
    assert!(engine.plans.lock().unwrap().is_empty());
    let outcome = run(&engine, "propose_plan('a', SCRATCH / 'full.md')").await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(engine.plans.lock().unwrap()[0].1.len(), MAX_PLAN);
}

#[tokio::test]
async fn another_mode_refuses_a_plan_file_before_it_is_read() {
    let mut engine = drafting(&[]);
    engine.plan_mode = false;
    let outcome = run(&engine, "propose_plan('a', SCRATCH / 'none')").await;
    let why = "plans can be proposed only in \"Plan first\" mode";
    assert!(outcome.summary().contains(why), "{}", outcome.summary());
}
