#![expect(
    unused_imports,
    reason = "convention prelude import; fixture uses no prelude types"
)]
use crate::prelude::*;

fn findings(source: &str) -> String {
    let parsed = ruff_python_parser::parse_module(source).expect("parse");
    super::check(source, parsed.syntax())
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
