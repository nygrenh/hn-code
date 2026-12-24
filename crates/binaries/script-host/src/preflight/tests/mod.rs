#![expect(
    unused_imports,
    reason = "convention prelude import; fixture uses no prelude types"
)]
use crate::prelude::*;

fn findings(source: &str) -> String {
    let parsed = ruff_python_parser::parse_module(source).expect("parse");
    super::check(source, &parsed, 2)
}

#[test]
fn module_return_is_located_in_characters() {
    let text = findings("x = 1\r\nif x: 'é'; return x\n");
    assert!(
        text.starts_with("script.py:2:12: error: `return`"),
        "{text}"
    );
    assert_eq!(findings("def f():\n    return 1\n"), "");
}

#[test]
fn only_the_first_findings_are_located_and_all_are_counted() {
    let text = findings(&"return 1\n".repeat(4));
    let places: Vec<&str> = text
        .lines()
        .filter_map(|line| line.split_once(": error").map(|(place, _)| place))
        .collect();
    assert_eq!(
        places,
        ["script.py:1:1", "script.py:2:1", "script.py", "script.py"]
    );
}

#[test]
fn reserved_names_cannot_be_rebound_at_module_level() {
    for source in [
        "tools = 1",
        "print = 1",
        "def store(): ...",
        "class load: ...",
        "import json as delete",
        "from re import compile as read_output",
        "for describe_tool in []: ...",
        "[tools := 1]",
    ] {
        assert!(
            findings(source).contains("provided by the script API"),
            "{source}"
        );
    }
    assert_eq!(findings("def f(load):\n    store = load\n"), "");
}

#[test]
fn recognizable_waits_are_reported() {
    assert!(findings("import time\ntime.sleep(1)").contains("sleep is unavailable"));
    assert!(findings("import asyncio\nawait asyncio.sleep(n)").contains("sleep is unavailable"));
    assert_eq!(findings("import asyncio\nawait asyncio.sleep(0)"), "");
    assert_eq!(findings("import time\ntime.sleep(0.0)"), "");
}

#[test]
fn awaiting_a_direct_function_names_it() {
    for source in [
        "await recall('a')",
        "x = (await recall('a'))['text']",
        "import asyncio\nawait asyncio.gather(tools.a(), recall('a'))",
        "import asyncio\nawait asyncio.gather(*[recall('a'), recall('b')])",
        "import asyncio\nawait asyncio.gather(*[recall(i) for i in ids])",
        "from asyncio import gather\nawait gather(recall('a'))",
    ] {
        let text = findings(source);
        assert!(
            text.contains("`recall` returns its value directly and is not awaited"),
            "{source}: {text}"
        );
        assert_eq!(text.lines().count(), 1, "{text}");
    }
    assert!(findings("await store('k', 1)").contains("`store` returns"));
    for source in [
        "recall('a')",
        "await tools.recall(id='a')",
        "await f(recall('a'))",
        // The script's own function of that name.
        "async def shape(x):\n    return x\nawait shape(1)",
        "async def f(load):\n    return await load(1)",
        "gather(recall('a'))",
    ] {
        assert_eq!(findings(source), "", "{source}");
    }
}

#[test]
fn keywords_of_gather_are_refused() {
    let text = findings("import asyncio\nawait asyncio.gather(f(), return_exceptions=True)");
    assert!(
        text.starts_with("script.py:2:27: error: `gather`"),
        "{text}"
    );
    assert!(text.contains("try/except"), "{text}");
    assert_eq!(findings("gather(f(), return_exceptions=True)"), "");
}
