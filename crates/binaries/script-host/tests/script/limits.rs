//! Hostile computing: deep recursion and native work the interpreter cannot interrupt.
use std::time::{Duration, Instant};

use agent::{MAX_SCRIPT_SOURCE_BYTES, ScriptOptions, ToolStatus};

use crate::support::{Engine, Plan, ok, run, run_with};

fn options(timeout: Duration) -> ScriptOptions {
    ScriptOptions::try_new(Some(timeout), None).unwrap()
}

#[tokio::test]
async fn runaway_nesting_is_an_error_and_never_a_lost_helper() {
    let deep = |open: &str, middle: &str, close: &str, count: usize| {
        format!(
            "print({}{middle}{})",
            open.repeat(count),
            close.repeat(count)
        )
    };
    for code in [
        "def f(n: int) -> int:\n    return f(n + 1)\nprint(f(0))".to_owned(),
        "import json\nx = []\nfor _ in range(5000):\n    x = [x]\nprint(json.dumps(x))".to_owned(),
        "import json\nprint(json.loads('[' * 5000 + ']' * 5000))".to_owned(),
        "x = []\nfor _ in range(5000):\n    x = [x]\nprint(x)".to_owned(),
        "x = []\nfor _ in range(5000):\n    x = [x]\ny = []\nfor _ in range(5000):\n    y = [y]\nprint(x == y)".to_owned(),
        deep("(", "1", ")", 5000),
        deep("[", "", "]", 5000),
        deep("-", "1", "", 5000),
        deep("not ", "1", "", 2500),
    ] {
        let engine = Engine::new(|_, _| ok(""));
        let outcome = run(&engine, &code).await;
        let shown: String = code.chars().take(60).collect();
        let summary = outcome.summary();
        // Printing nested data shortens it; everything else is a located error.
        let ended = summary.contains("script finished") == code.ends_with("print(x)");
        assert!(ended && !summary.contains("engine"), "{shown}: {summary}");
    }
}

#[tokio::test]
async fn a_catastrophic_regex_ends_by_its_own_limit() {
    let engine = Engine::new(|_, _| ok(""));
    let code = r"import re
print(re.match('(a*)*(a*)*(a*)*b\\1', 'a' * 60))";
    let outcome = run(&engine, code).await;
    assert!(
        outcome.summary().contains("Max limit for backtracking"),
        "{outcome:?}"
    );
}

/// One big-integer operation never returns to the interpreter's clock check.
#[tokio::test]
async fn native_work_that_ignores_the_clock_is_killed_with_its_helper() {
    let engine = Engine::new(|_, _| ok(""));
    let code = "x = 3 ** 4000000\nprint(len(str(x * x)))\nawait tools.write(path='w', content='')";
    let limit = Duration::from_millis(500);
    let started = Instant::now();
    let outcome = run_with(&engine, code, options(limit)).await;
    assert_eq!(outcome.status(), &ToolStatus::TimedOut, "{outcome:?}");
    assert!(
        outcome
            .summary()
            .contains("used its 500 ms of compute time")
    );
    // The helper got its grace period, so it did not stop by itself.
    assert!(started.elapsed() >= limit + Duration::from_secs(2));
    assert!(engine.started().is_empty());
}

/// The interpreter refuses `task.cancel()`, so a started call always runs to its own end.
#[tokio::test]
async fn cancelling_the_task_of_a_started_call_does_not_stop_the_call() {
    for (tool, args) in [
        ("read_file", "path='a'"),
        ("write", "path='a', content='x'"),
    ] {
        let slow = || {
            Engine::new(|_, args| {
                let slow = if args.contains("\"a\"") { 400 } else { 0 };
                Plan::Ok("body".to_owned(), Duration::from_millis(slow))
            })
        };
        let started = format!(
            "import asyncio\n\
             async def work():\n    return await tools.{tool}({args})\n\
             task = asyncio.create_task(work())\n\
             await tools.read_file(path='b')\n"
        );
        let engine = slow();
        let outcome = run(&engine, &format!("{started}task.cancel()")).await;
        assert!(
            outcome.summary().contains("does not support cancelling"),
            "{outcome:?}"
        );
        assert_eq!(engine.started().len(), 2, "{tool}");
        assert_eq!(outcome.script_report().unwrap().undelivered(), 1, "{tool}");

        let caught = "try:\n    task.cancel()\nexcept NotImplementedError:\n    pass\n\
                      result = await task\nprint('kept', result['call_id'])";
        let engine = slow();
        let outcome = run(&engine, &format!("{started}{caught}")).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
        assert!(engine.printed().contains("kept"), "{tool}");
        assert_eq!(engine.started().len(), 2, "{tool}: started once");
    }
}

/// Models put whole files into a script, so the largest source is mostly one literal.
#[tokio::test]
async fn a_script_of_the_largest_size_hands_its_literal_over_whole() {
    let start = "await tools.write(path='a', content='''";
    let end = "''')\nprint('sent')\nraise ValueError('late')";
    for line in ["one line of a document\n", "é漢\u{1f600} \\\" text\n"] {
        let room = MAX_SCRIPT_SOURCE_BYTES - start.len() - end.len();
        let text = line.repeat(room / line.len());
        let pad = "-".repeat(room - text.len());
        let code = format!("{start}{text}{pad}{end}");
        assert_eq!(code.len(), MAX_SCRIPT_SOURCE_BYTES);
        let engine = Engine::new(|_, _| ok(""));
        let outcome = run(&engine, &code).await;
        assert_eq!(engine.printed(), "sent\n");
        let started = engine.started();
        let args = started[0].strip_prefix("write ").expect("a write");
        let args: serde_json::Value = serde_json::from_str(args).unwrap();
        let sent = args["content"].as_str().unwrap();
        assert!(sent == format!("{}{pad}", text.replace("\\\"", "\"")));
        // The error behind the literal still names its line and shows it.
        let line = code.lines().count();
        let summary = outcome.summary();
        assert!(
            summary.contains(&format!("script.py:{line}:7: ValueError: late")),
            "{summary}"
        );
        assert!(
            summary.contains(&format!("{line} | raise ValueError('late')")),
            "{summary}"
        );
    }
}
