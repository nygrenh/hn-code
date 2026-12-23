//! What the model reads when a script is wrong.
use agent::{ScriptOptions, ToolStatus};

use crate::support::{Engine, Plan, ok, run, run_with};

async fn summary(code: &str) -> String {
    let engine = Engine::new(|_, _| ok("body"));
    let outcome = run(&engine, code).await;
    assert!(
        matches!(outcome.status(), ToolStatus::Error { .. }),
        "{code}\n{outcome:?}"
    );
    outcome.summary().to_owned()
}

#[tokio::test]
async fn findings_are_located_and_hinted() {
    for (code, expected) in [
        (
            "x = 1\nprint(json.dumps(x))",
            &[
                "script.py:2:7:",
                "   2 | print(json.dumps(x))",
                "     |       ^",
                "add `import json`",
            ][..],
        ),
        (
            "await tools.read_fil(path='a')",
            &["tools similar to `read_fil`: read_file"],
        ),
        (
            "print(total)",
            &["only load(key) returns values of earlier scripts"],
        ),
        (
            "await read_file(path='a')",
            &["call it as `await tools.read_file(...)`"],
        ),
        ("await tools.read_file('a')", &["script.py:1:"]),
        ("await tools.read_file(path=1)", &["script.py:1:"]),
        (
            "tools.write(path='a', content='b')",
            &["script.py:1:", "after `await`"],
        ),
        ("def f(:\n  pass", &["script.py:1:"]),
        ("return 1", &["script.py:1:1:", "return"]),
        ("tools = 1", &["provided by the script API"]),
        ("import time\ntime.sleep(5)", &["sleep is unavailable"]),
        ("x = {}\nx['k']", &["script.py:2:", "KeyError"]),
        ("raise ValueError()", &["ValueError (no message)"]),
        (
            "import asyncio\nawait asyncio.gather(tools.read_file(path='a'), return_exceptions=True)",
            &["try/except"],
        ),
        ("open('/etc/passwd')", &["script.py:1:"]),
    ] {
        let text = summary(code).await;
        assert!(text.len() <= 2100, "{text}");
        for part in expected {
            assert!(text.contains(part), "{code}\nwanted {part}\n{text}");
        }
    }
}

#[tokio::test]
async fn many_findings_are_bounded() {
    let text = summary(&"print(missing)\n".repeat(30)).await;
    assert!(text.contains("22 more findings omitted"), "{text}");
    assert!(text.len() <= 2100);
}

#[tokio::test]
async fn silent_scripts_get_a_hint() {
    let engine = Engine::new(|_, _| ok(""));
    let outcome = run(&engine, "async def main():\n    print('x')").await;
    assert!(
        outcome.summary().contains("add `await main()`"),
        "{}",
        outcome.summary()
    );
    let outcome = run(&engine, "x = 1").await;
    assert!(
        outcome.summary().contains("no output"),
        "{}",
        outcome.summary()
    );
    assert!(outcome.output_preview().is_empty());
}

#[tokio::test]
async fn limits_name_themselves() {
    let engine = Engine::new(|_, _| ok(""));
    let options = |timeout, bytes| ScriptOptions::try_new(timeout, bytes).unwrap();
    let half = Some(std::time::Duration::from_millis(500));
    let outcome = run_with(&engine, "while True:\n    pass", options(half, None)).await;
    assert_eq!(outcome.status(), &ToolStatus::TimedOut);
    assert!(
        outcome.summary().contains("500 ms of compute time"),
        "{}",
        outcome.summary()
    );

    // Raising the same exception is not the limit.
    let outcome = run(&engine, "raise TimeoutError('mine')").await;
    assert!(matches!(outcome.status(), ToolStatus::Error { .. }));

    let catching =
        "while True:\n    try:\n        print('x' * 100)\n    except BaseException:\n        pass";
    let outcome = run_with(&engine, catching, options(half, Some(1000))).await;
    assert_ne!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert!(engine.printed().len() <= 1000);

    let hoard = "x = []\nwhile True:\n    x.append('x' * 1000000 + str(len(x)))";
    let outcome = run(&engine, hoard).await;
    assert!(
        outcome.summary().to_lowercase().contains("memory"),
        "{}",
        outcome.summary()
    );
}

/// After the output limit no caught error lets the script go on to an effect.
#[tokio::test]
async fn a_caught_output_limit_still_stops_effects() {
    let engine = Engine::new(|_, _| ok(""));
    let code = "try:\n    print('x' * 5000)\nexcept BaseException:\n    pass\nawait tools.write(path='w', content='1')";
    let options = ScriptOptions::try_new(None, Some(1000)).unwrap();
    let outcome = run_with(&engine, code, options).await;
    assert!(
        outcome.summary().contains("output limit"),
        "{}",
        outcome.summary()
    );
    assert!(engine.started().is_empty());
}

#[tokio::test]
async fn every_prompt_example_runs() {
    use agent::DelegatedTool as _;
    let prompt = crate::support::fixture()
        .tool
        .prompt_fragment(&crate::support::callables())
        .unwrap();
    let blocks = prompt
        .split("Example:\n\n```python\n")
        .skip(1)
        .map(|rest| rest.split_once("```").unwrap().0.to_owned())
        .collect::<Vec<_>>();
    assert_eq!(blocks.len(), 3);
    for code in blocks {
        let engine = Engine::new(|_, _| ok("old"));
        let outcome = run(&engine, &code).await;
        assert_eq!(
            outcome.status(),
            &ToolStatus::Ok,
            "{code}\n{}",
            outcome.summary()
        );
        assert!(!engine.started().is_empty());
    }
}

#[test]
fn the_prompt_names_the_preferred_command_line_tools() {
    use agent::DelegatedTool as _;
    let prompt = crate::support::fixture()
        .tool
        .prompt_fragment(&crate::support::callables())
        .unwrap();
    // The last sentence fails here if the description is clipped.
    for text in [
        "When installed, prefer `rg` to `",
        "`rg -c \"\"` counts lines per file",
        "`fd -S +100k` finds large files",
        "If installed, use `ast-grep` for",
        "misses code inside Rust macros",
        "`uv run` for",
        "The project's own tooling comes first.",
        "`output` has stdout and stderr combined",
        "skipped and counted in `skipped`.",
    ] {
        assert!(prompt.contains(text), "{text}\n{prompt}");
    }
}

#[test]
fn the_prompt_states_how_much_output_is_shown() {
    use agent::DelegatedTool as _;
    let prompt = crate::support::fixture()
        .tool
        .prompt_fragment(&crate::support::callables())
        .unwrap();
    let shown = agent::MAX_TOOL_PREVIEW_BYTES;
    assert_eq!(shown % 1024, 0);
    let text = format!("you see only about {} KB", shown / 1024);
    assert!(prompt.contains(&text), "{text}\n{prompt}");
}

/// A script that ignores `truncated` cannot hide it, and whole results add nothing.
#[tokio::test]
async fn truncated_calls_are_named_even_when_the_script_ignores_them() {
    let engine = Engine::new(|name, args| match name {
        "search" if args.contains("cut") => Plan::Cut("reason", "walk_limit"),
        "run_command" => Plan::Cut("capture_loss", "capture_limit"),
        _ => ok("body"),
    });
    let marker = "truncated results";
    let one = "r = await tools.search(pattern='cut')\nprint('matches:', r['matches'])";
    let several = "import asyncio\nawait asyncio.gather(*[tools.search(pattern='cut') for _ in range(3)])\nawait tools.run_command(command='make')\nawait tools.read_file(path='a')\nNone";
    let failing = "await tools.search(pattern='cut')\nraise ValueError('late')";
    let whole = "print((await tools.search(pattern='all'))['text'])";
    for (code, expected) in [
        (one, Some("search (walk_limit)")),
        (
            several,
            Some("run_command (capture_limit), 3x search (walk_limit)"),
        ),
        (failing, Some("search (walk_limit)")),
        (whole, None),
    ] {
        let outcome = run(&engine, code).await;
        let lines = outcome
            .summary()
            .lines()
            .filter(|line| line.contains(marker));
        let expected = expected.map(|calls| format!("{marker}, data is missing: {calls}"));
        assert_eq!(
            lines.collect::<Vec<_>>(),
            Vec::from_iter(expected.as_deref()),
            "{code}"
        );
    }
}
