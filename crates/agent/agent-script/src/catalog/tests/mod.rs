#![allow(
    clippy::assertions_on_result_states,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    reason = "test assertions and fixtures"
)]
use crate::prelude::*;

use std::time::Duration;

use agent::{Effect, OutputKind, ToolDeadlines, ToolName};

use super::{ScriptCatalog, full_description, nearest};

fn tool(name: &str, description: &str, schema: &str) -> ToolDescriptor {
    ToolDescriptor::try_new(
        ToolName::try_new(name).unwrap(),
        description,
        schema,
        Effect::External.into(),
        ToolDeadlines::try_new(Duration::from_secs(1), Duration::from_secs(1)).unwrap(),
        OutputKind::Text,
    )
    .unwrap()
}

fn catalog(tools: Vec<ToolDescriptor>) -> ScriptCatalog {
    ScriptCatalog::new(&CallableSet::try_new(tools).unwrap())
}

const PLAIN: &str = r#"{"type":"object"}"#;

#[test]
fn order_does_not_change_a_byte() {
    let tools = || {
        ["b", "a", "c"]
            .map(|name| tool(name, "text", PLAIN))
            .to_vec()
    };
    let mut reversed = tools();
    reversed.reverse();
    let (one, two) = (catalog(tools()), catalog(reversed));
    assert_eq!(one.stubs(), two.stubs());
    assert_eq!(one.names(), ["a", "b", "c"]);
}

#[test]
fn schemas_become_keyword_parameters() {
    let schema = r##"{"type":"object","required":["mode","where"],"properties":{
        "where":{"$ref":"#/$defs/place"},
        "mode":{"enum":["fast","slow",null]},
        "limit":{"type":"integer","minimum":1,"maximum":9,"default":3,"description":"How\nmany"},
        "tags":{"type":"array","items":{"type":["string","null"]}},
        "extra":{"type":"object"}},
        "$defs":{"place":{"type":"object","required":["line"],"properties":{"line":{"type":"integer"},"file":{"type":"string"}}}}}"##;
    let stubs = catalog(vec![tool("run", "Runs.", schema)])
        .stubs()
        .to_owned();
    for part in [
        "async def run(self, *, mode: Literal[\"fast\", \"slow\", None], where: _run__where, extra: dict[str, Any] = ..., limit: int = ..., tags: list[str | None] = ...) -> Any:",
        "class _run__where(TypedDict):\n    line: int\n    file: NotRequired[str]\n",
        "# limit: How many (default 3) (min 1) (max 9)",
        "The result type is unknown",
    ] {
        assert!(stubs.contains(part), "wanted {part}\n{stubs}");
    }
}

#[test]
fn a_bad_tool_never_hides_another() {
    let cyclic = r##"{"type":"object","properties":{"a":{"$ref":"#/properties/a"}}}"##;
    let mut tools = vec![tool("good", "text", PLAIN)];
    for (name, schema) in [
        ("import", PLAIN),
        ("with-dash", PLAIN),
        ("__init__", PLAIN),
        ("cyclic", cyclic),
        (
            "dangling",
            r##"{"type":"object","properties":{"a":{"$ref":"#/nope"}}}"##,
        ),
        (
            "keyword",
            r#"{"type":"object","properties":{"from":{"type":"string"}}}"#,
        ),
        (
            "inject",
            r#"{"type":"object","properties":{"a: int):\n  x":{"type":"string"}}}"#,
        ),
    ] {
        let Ok(name) = ToolName::try_new(name) else {
            continue;
        };
        tools.push(tool(name.as_str(), "text", schema));
    }
    let count = tools.len();
    let catalog = catalog(tools);
    assert_eq!(catalog.names(), ["good"]);
    assert_eq!(catalog.omitted().len(), count - 1);
    assert!(count > 4);
    assert!(
        catalog
            .omitted()
            .iter()
            .all(|tool| !tool.reason().is_empty())
    );
}

#[test]
fn descriptions_stay_comments_and_within_budget() {
    let hostile = "first\rclass _Tools: pass\u{2028}x\n    async def evil(self): ...";
    let stubs = catalog(vec![tool("a", hostile, PLAIN)]).stubs().to_owned();
    assert!(
        stubs
            .lines()
            .filter(|line| line.contains("evil") || line.contains("pass x"))
            .all(|line| line.trim_start().starts_with('#')),
        "{stubs}"
    );
    assert!(!stubs.contains('\r'));

    let long = "é".repeat(1500);
    let tools = (0..20).map(|n| tool(&format!("t{n}"), &long, PLAIN));
    let catalog = catalog(tools.collect());
    assert_eq!(catalog.names().len(), 20);
    // The helper declarations do not grow with the tools.
    let grown = catalog.stubs().len() - super::HELPERS.len();
    assert!(grown < 23 * 512, "{grown}");
    assert!(catalog.stubs().contains("describe_tool(\"t9\")"));
    let full = full_description(&tool("a", &long, PLAIN));
    assert!(full.starts_with(&long));
}

#[test]
fn nearest_names_rank_by_distance() {
    let names = [
        "edit",
        "glob",
        "read_file",
        "run_command",
        "search",
        "write",
    ];
    assert_eq!(nearest("read_fil", names.into_iter(), 5), ["read_file"]);
    assert_eq!(nearest("wrte", names.into_iter(), 5)[0], "write");
    assert!(nearest("deploy_cluster", names.into_iter(), 5).is_empty());
}
