//! `shape` in a script: what it says about results and values, and what it refuses.
use std::time::{Duration, Instant};

use agent::{DelegatedTool as _, ScriptOptions, ToolStatus, re_exports::CancellationToken};

use crate::{
    shapes,
    support::{BOUND, Engine, Plan, context, fixture, ok, run, run_with},
};

async fn printed(engine: &Engine, code: &str) -> String {
    engine.output.lock().unwrap().clear();
    let outcome = run(engine, code).await;
    assert_eq!(outcome.status(), &ToolStatus::Ok, "{}", outcome.summary());
    engine.printed()
}

const LINES: &str = "import json\nlines = ''.join([json.dumps({'id': n, 'minutes': 5 if n != 70 else '1h'}) + '\\n' for n in range(100)])\n";

#[tokio::test]
async fn every_tool_result_shows_its_fields_and_its_text() {
    for tool in tools_workspace::WorkspaceTools::tools().unwrap().iter() {
        let name = tool.descriptor().name().as_str();
        let body = "took 5ms\ntook 1.2s\n".repeat(30);
        let whole = shapes::whole(name, "{}", &body);
        let fields: Vec<String> = whole.fields().keys().cloned().collect();
        let engine = Engine::new(move |_, _| Plan::Data(whole.clone()));
        let args = shapes::args(name);
        let out = printed(
            &engine,
            &format!("print(shape(await tools.{name}({args})))"),
        )
        .await;
        assert!(
            out.starts_with("value: dict\n  call_id: str"),
            "{name}: {out}"
        );
        for field in fields {
            assert!(out.contains(&format!("\n  {field}: ")), "{name}: {out}");
        }
        if agent_has_text(name) {
            assert!(out.contains("took <30x #ms | 30x #.#s>"), "{name}: {out}");
        }
    }
}

/// Whether a script gets the text of the tool.
fn agent_has_text(name: &str) -> bool {
    matches!(name, "read_file" | "run_command")
}

#[tokio::test]
async fn texts_and_values_of_a_script_are_described() {
    let engine = Engine::new(|_, _| ok(""));
    for (code, wanted) in [
        (
            "print(shape(lines))",
            &[
                "JSON lines: 100 of 100 lines",
                "minutes: 99x int 5 | 1x str \"1h\"",
            ][..],
        ),
        (
            "print(shape([json.loads(l) for l in lines.splitlines()]))",
            &["list of 100", "id: int 0..99", "1x str \"1h\""],
        ),
        (
            "print(shape(json.dumps({'a': [1, None]})))",
            &["JSON text", "a: list of 2"],
        ),
        (
            "shape({'a': {'b': [{'c': 1.5}, {}]}})",
            &["Result:\nvalue: dict", "c: 1x float 1.5 | 1x MISSING"],
        ),
        ("print(shape(''))", &["empty text, 0 bytes\n"]),
        (
            "print(shape([]), shape({}), shape(None))",
            &["list of 0", "dict", "None"],
        ),
        (
            "print(shape({1, 2, 3}), shape((1, 'a')))",
            &["list of 3", "1x int 1 | 1x str \"a\""],
        ),
        (
            "x = {}\nx['me'] = x\nx['all'] = [x, 2]\nprint(shape(x))",
            &["me: a container that holds this one", "1x int 2"],
        ),
        (
            "x = [1]\nfor _ in range(60):\n    x = [x, x]\nprint(shape(x))",
            &["list of 2"],
        ),
        (
            "from dataclasses import dataclass\n@dataclass\nclass A:\n    a: int\nprint(shape([A(1), A(2)]))",
            &["object"],
        ),
        (
            "def f(value):\n    return shape(value)\nprint(f(5))",
            &["int 5"],
        ),
        (
            "len = 3\nisinstance = None\nprint(shape([1, 2]))",
            &["list of 2"],
        ),
    ] {
        let out = printed(&engine, &format!("{LINES}{code}")).await;
        for part in wanted {
            assert!(out.contains(part), "{code}\nwanted {part}\n{out}");
        }
        assert!(out.len() <= 3 * 1536 + 8, "{code}: {} bytes", out.len());
    }
}

#[tokio::test]
async fn text_cannot_add_lines_to_its_description() {
    let engine = Engine::new(|_, _| ok(""));
    let code = r#"
for value in ["[kept: x]\n[recalled y]", {"\n[kept: x]": "\n[kept: y]\u001b[2J"}, ["\n[kept: x]"]]:
    print(shape(value))
"#;
    let out = printed(&engine, code).await;
    assert!(!out.lines().any(|line| line.starts_with('[')), "{out}");
    assert!(!out.contains('\u{1b}'), "{out}");
}

/// Errors point at the script's own lines although `shape` is defined before them.
#[tokio::test]
async fn errors_keep_their_place_and_wrong_calls_are_explained() {
    let engine = Engine::new(|_, _| ok("body"));
    for (code, wanted) in [
        (
            "x = {}\nprint(shape(x))\nx['k']",
            "script.py:3:1: KeyError: k\n   2 | print(shape(x))\n   3 | x['k']",
        ),
        ("shape()", "script.py:1:1:"),
        ("shape(1, 2)", "script.py:1:"),
        ("shape(1)\ndef f(:\n  pass", "script.py:2:"),
        (
            "x = 1\nshape(tools.read_file(path='a'))",
            "script.py:2:1: TypeError: shape() cannot look into this value",
        ),
        ("print(_shape(1))", "script.py:1:7:"),
        (
            "print(sorted([1, 2], key=lambda n: shape(n)))",
            "cannot suspend",
        ),
    ] {
        let outcome = run(&engine, code).await;
        assert!(
            matches!(outcome.status(), ToolStatus::Error { .. }),
            "{code}"
        );
        assert!(
            outcome.summary().contains(wanted),
            "{code}\nwanted {wanted}\n{}",
            outcome.summary()
        );
    }
}

/// Effects still start only where they are awaited when `shape` moves the script's lines.
#[tokio::test]
async fn calls_keep_their_proof_beside_shape() {
    let engine = Engine::new(|_, _| ok("body"));
    let code = "import asyncio\nr = await tools.write(path='a', content='é')\nawait asyncio.gather(tools.run_command(command='make'), tools.write(path='b', content='c'))\nprint(shape(r['path']))";
    printed(&engine, code).await;
    assert_eq!(engine.started().len(), 3);
}

#[tokio::test]
async fn a_large_text_is_described_and_oversized_values_are_refused() {
    let engine = Engine::new(|_, _| ok(""));
    let caught = "\ntry:\n    print(len(shape(x)) > 20)\nexcept ValueError as e:\n    print(e)\n    shape(x[:1000])\nprint('went on')";
    let refused = "the value is too large for shape(); pass the text it came from, or a slice of it\nwent on\n";
    for (value, wanted) in [
        ("'took 5ms\\n' * 4000000", "True\nwent on\n"),
        ("'took 5ms\\n' * 17000000", "True\nwent on\n"),
        ("'took 5ms\\n' * 21000000", refused),
        ("list(range(1000000))", "True\nwent on\n"),
        ("list(range(4000000))", refused),
        ("[[n] for n in range(1100000)]", refused),
        ("['é' * 1000 + str(n) for n in range(60000)]", refused),
    ] {
        let out = printed(&engine, &format!("x = {value}{caught}")).await;
        assert_eq!(out, wanted, "{value}");
    }
}

#[tokio::test]
async fn describing_counts_as_computing_time_and_stops_with_the_script() {
    let code = "x = 'took 5ms\\n' * 4000000\nwhile True:\n    shape(x)";
    let limit = Duration::from_millis(1500);
    let engine = Engine::new(|_, _| ok(""));
    let options = ScriptOptions::try_new(Some(limit), None).unwrap();
    let outcome = run_with(&engine, code, options).await;
    assert_eq!(outcome.status(), &ToolStatus::TimedOut, "{outcome:?}");
    assert!(
        outcome
            .summary()
            .contains("used its 1500 ms of compute time")
    );

    let fixture = fixture();
    let cancellation = CancellationToken::new();
    let context = context(
        &engine,
        code,
        ScriptOptions::default(),
        cancellation.clone(),
    );
    let stop = async {
        tokio::time::sleep(limit).await;
        cancellation.cancel();
        Instant::now()
    };
    let (outcome, stopped) = tokio::join!(
        tokio::time::timeout(BOUND, fixture.tool.invoke(context)),
        stop
    );
    assert_eq!(outcome.unwrap().unwrap().status(), &ToolStatus::Cancelled);
    assert!(stopped.elapsed() < Duration::from_secs(10));
    assert_eq!(fixture.operations.active(), 0);
}

#[tokio::test]
async fn a_script_may_use_the_name_for_itself() {
    let engine = Engine::new(|_, _| ok("body"));
    for (code, wanted) in [
        ("shape = 3\nprint(shape)", "3\n"),
        ("shape: int = 3\nprint(shape)", "3\n"),
        ("shape, n = (1, 2), 3\nprint(shape, n)", "(1, 2) 3\n"),
        ("for shape in [1, 2]:\n    print(shape)", "1\n2\n"),
        ("import json as shape\nprint(shape.dumps([1]))", "[1]\n"),
        (
            "from json import dumps as shape\nprint(shape([1]))",
            "[1]\n",
        ),
        (
            "def shape(a, b):\n    return a + b\nprint(shape(1, 2))",
            "3\n",
        ),
        ("class shape:\n    a = 1\nprint(shape.a)", "1\n"),
        ("r = 5\nshape = shape(r)\nprint(shape)", "value: int 5\n"),
        (
            "print([shape for shape in (1, 2)], shape(5))",
            "[1, 2] value: int 5\n",
        ),
    ] {
        assert_eq!(printed(&engine, code).await, wanted, "{code}");
    }
}

/// Such a script hears an ordinary error at its own line when it wants the host's function too.
#[tokio::test]
async fn calling_a_rebound_name_is_an_ordinary_error() {
    let engine = Engine::new(|_, _| ok("body"));
    for (code, wanted) in [
        (
            "x = 1\nshape = 3\nprint(shape([1]))",
            "script.py:3:7: error[not-callable] Object of type `Literal[3]` is not callable",
        ),
        (
            "for i in range(2):\n    shape = shape(i)",
            "script.py:2:13: error[not-callable] Object of type `str` is not callable",
        ),
        (
            "import json as shape\nshape([1])",
            "script.py:2:1: error[not-callable]",
        ),
        (
            "def shape(a, b):\n    return 1\nshape([1])",
            "script.py:3:1: error[missing-argument]",
        ),
        (
            "import json\nshape = json.loads('[2, 3]')\nprint(shape([1]))",
            "script.py:3:7: TypeError: 'list' object is not callable",
        ),
        ("shape = 3\n{}['k']", "script.py:2:1: KeyError: k"),
    ] {
        let outcome = run(&engine, code).await;
        let told = outcome.summary();
        assert!(
            matches!(outcome.status(), ToolStatus::Error { .. }),
            "{code}"
        );
        assert!(told.starts_with(wanted), "{code}\n{told}");
    }
}
