//! What the model reads when a script is wrong.
use agent::{ScriptOptions, ToolStatus};

use crate::support::{Engine, Plan, ok, read_only, run, run_allowed, run_with};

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
            "import json\njson.loads('[1, 2]\\nwarning: late')",
            &["line 2 column 1 (char 7); near \"[1, 2]\\nwarning: late\""],
        ),
        (
            "import json\njson.loads('')",
            &["Expecting value: line 1 column 1 (char 0); the text is empty"],
        ),
        (
            "ids = ['x']\nprint(sorted(recall(i) for i in ids))",
            &["cannot suspend", "use a list comprehension or a loop here"],
        ),
        (
            "import asyncio\nawait asyncio.gather(tools.read_file(path='a'), return_exceptions=True)",
            &["try/except"],
        ),
        (
            "import asyncio\nawait asyncio.gather(recall('00000000'), recall('00000001'))",
            &[
                "script.py:2:22:",
                "`recall` returns its value directly and is not awaited",
                "   2 | await asyncio.gather(recall(",
            ],
        ),
        // Only the interpreter sees these.
        (
            "import asyncio\ncalls = [load('a'), load('b')]\nawait asyncio.gather(*calls)",
            &["script.py:3:", "recall, load and the other helpers return"],
        ),
        (
            "x = load('a')\nawait x",
            &["script.py:2:", "recall, load and the other helpers return"],
        ),
        (
            "x = read_output('00000000')\nawait x",
            &["script.py:2:", "recall, load and the other helpers return"],
        ),
        ("open('/etc/passwd')", &["script.py:1:"]),
        // Names results do not have.
        (
            "r = await tools.search(pattern='a')\nprint(r['text'])",
            &["script.py:2:", "text"],
        ),
        (
            "r = await tools.find_files()\nfor f in r['files'].splitlines():\n    print(f)",
            &["script.py:2:", "splitlines"],
        ),
        (
            "r = await tools.run_command(command='x')\nprint(r['exitCode'])",
            &["script.py:2:", "exitCode"],
        ),
        (
            "r = await tools.read_file(path='a')\nprint(r['output_ref'], r['file_size'])",
            &["script.py:2:", "output_ref", "file_size"],
        ),
        (
            "r = await tools.edit(path='a', old='b', new='c')\nprint(r['changed'])",
            &["script.py:2:", "changed"],
        ),
        (
            "r = await tools.search(pattern='a')\nfor m in r['matches']:\n    print(m['file'])",
            &["script.py:3:", "file"],
        ),
    ] {
        let text = summary(code).await;
        assert!(text.len() <= 2100, "{text}");
        for part in expected {
            assert!(text.contains(part), "{code}\nwanted {part}\n{text}");
        }
    }
}

/// The prompt lists every tool in every mode, so the checker must say why one is missing.
#[tokio::test]
async fn a_tool_the_mode_refuses_is_named_before_anything_runs() {
    let read = "r = await tools.read_file(path='a')\n";
    for (code, expected) in [
        (
            "await tools.edit(path='a', old='b', new='c')",
            "script.py:2:7: tools.edit is not permitted in this mode\n   1 | r =",
        ),
        (
            "print((await tools.run_command(command='ls'))['output'])",
            "script.py:2:14: tools.run_command is not permitted in this mode\n",
        ),
        (
            "await write(path='a', content='b')",
            "hint: tools.write is not permitted in this mode",
        ),
    ] {
        let engine = Engine::new(|_, _| ok("body"));
        let code = format!("{read}{code}");
        let outcome = run_allowed(&engine, &code, ScriptOptions::default(), read_only()).await;
        let text = outcome.summary();
        assert!(matches!(outcome.status(), ToolStatus::Error { .. }));
        assert!(text.contains(expected), "wanted {expected}\n{text}");
        for wrong in ["has no attribute", "no tool", "similar"] {
            assert!(!text.contains(wrong), "{text}");
        }
        assert!(engine.started().is_empty());
    }
    let engine = Engine::new(|_, _| ok("body"));
    let code = "try:\n    describe_tool('edit')\nexcept ValueError as error:\n    print(error)";
    run_allowed(&engine, code, ScriptOptions::default(), read_only()).await;
    assert_eq!(engine.printed(), "`edit` is not permitted in this mode\n");
}

#[tokio::test]
async fn many_findings_are_bounded() {
    let text = summary(&"print(missing)\n".repeat(30)).await;
    assert!(text.contains("22 more findings omitted"), "{text}");
    assert!(text.len() <= 2100);
}

/// The longest error of a tool, that of `edit`, reaches the model whole and on its own lines.
#[tokio::test]
async fn a_long_error_of_a_tool_is_not_cut() {
    let text =
        summary("raise RuntimeError('edit failed\\n' + '    1 | line\\n' * 75 + 'end')").await;
    assert!(text.contains("\n    1 | line\nend"), "{text}");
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

/// A list cut after sorting by size still has the largest files, so only other cuts warn.
#[tokio::test]
async fn the_largest_files_example_warns_only_when_large_files_may_be_missing() {
    use agent::DelegatedTool as _;
    let prompt = crate::support::fixture()
        .tool
        .prompt_fragment(&crate::support::callables())
        .unwrap();
    let code = prompt
        .split("```python\n")
        .filter_map(|rest| rest.split_once("```"))
        .map(|(code, _)| code)
        .find(|code| code.contains("sort=\"size\""))
        .unwrap();
    for (reason, warns) in [
        ("file_limit", false),
        ("size_limit", false),
        ("walk_limit", true),
        ("stopped", true),
    ] {
        let engine = Engine::new(move |_, _| Plan::Cut(reason));
        let outcome = run(&engine, code).await;
        assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
        let printed = engine.printed();
        assert_eq!(printed.contains("may be missing"), warns, "{printed}");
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

/// The prompt sends every calculation to a script, so what models use for it must be exact.
#[tokio::test]
async fn a_script_without_calls_calculates_exactly() {
    use agent::DelegatedTool as _;
    let prompt = crate::support::fixture()
        .tool
        .prompt_fragment(&crate::support::callables())
        .unwrap();
    for text in [
        "Never calculate in your head",
        "or else one that calls no tools",
    ] {
        assert!(prompt.contains(text), "{text}\n{prompt}");
    }
    let code = r#"
from datetime import date
from decimal import ROUND_HALF_UP, Decimal
import math
import statistics
print(2**100, -7 // 2, math.comb(50, 25), statistics.mean([1, 2, 6]))
print(Decimal("0.1") + Decimal("0.2"), Decimal("2.675").quantize(Decimal("0.01"), ROUND_HALF_UP))
print((date(2026, 11, 5) - date(2026, 3, 17)).days)
"#;
    let engine = Engine::new(|_, _| ok(""));
    let outcome = run(&engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    assert_eq!(
        engine.printed(),
        "1267650600228229401496703205376 -4 126410606437752 3\n0.3 2.68\n233\n"
    );
    assert!(engine.started().is_empty());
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
        "search" if args.contains("cut") => Plan::Cut("walk_limit"),
        "run_command" => Plan::Cut("capture_limit"),
        _ => ok("body"),
    });
    let marker = "truncated results";
    let one = "r = await tools.search(pattern='cut')\nprint('matches:', r['matches'])";
    let several = "import asyncio\nawait asyncio.gather(*[tools.search(pattern='cut') for _ in range(3)])\nawait tools.run_command(command='make')\nawait tools.read_file(path='a')\nNone";
    let failing = "await tools.search(pattern='cut')\nraise ValueError('late')";
    let whole = "print((await tools.search(pattern='all'))['matches'])";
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
