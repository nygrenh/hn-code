//! The text that teaches a model to write scripts.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use crate::catalog::ScriptCatalog;

/// The provider description of `run_script`.
pub(crate) const DESCRIPTION: &str = "Run Python source using the supplied API. Call tools with await and keyword arguments. Only printed output and the last expression come back; filter and summarize data inside the script. Calls are real and effects are retained on failure. Each script starts fresh. Supply code in the code string, without Markdown fences.";

/// The provider input schema of `run_script`.
pub(crate) const INPUT_SCHEMA: &str = r##"{"type":"object","properties":{"code":{"type":"string","description":"Python source. An optional first line `# options: {\"timeout_ms\": n, \"max_output_bytes\": n}` bounds computing time (at most 120000) and kept output."}},"required":["code"],"additionalProperties":false}"##;

/// The rules, before the declarations.
const RULES: &str = r#"## Scripts

run_script runs Python with these rules:
- Every tool call is `await tools.name(key=value)`. It takes keyword arguments and returns a dict: `result["key"]`.
- Await a call that changes anything right where you write it, or pass it directly to an awaited `asyncio.gather(...)`. Stored in a variable or a task it never starts.
- Independent calls run at the same time in `await asyncio.gather(tools.a(...), tools.b(...))` or `await asyncio.gather(*[tools.a(path=p) for p in paths])`. Generator expressions do not work there. Never gather calls that touch the same path.
- Only printed text and the value of the last expression come back, and you see only about 4 KB per script, its start and end. `store` a larger result in the same script and print parts or a summary.
- A failed call raises an exception that try/except can catch. A command that exits with an error does not raise: check `result["exitCode"]`. A denied call ends the script. Calls that ran are never undone.
- Every script starts with no variables or imports. `store(key, value)` keeps a JSON-like value for later scripts if this script succeeds; `load(key)` returns it or None.
- Outputs too long to show stay readable: `print(read_output("<call id>", offset=0)["text"])`. `kind="calls"` lists the calls of a script, `kind="scripts"` the scripts of a turn; their `next_cursor` continues the list.
- A Python subset with json, re, asyncio, math and similar modules. No files, network, processes, sleep, classes with inheritance from exceptions, or `return` at top level. Use tools instead.
- The source is type checked before it runs; a finding means nothing ran.
"#;

/// Examples, each with the tools it needs. Tests run every one of them.
pub(crate) const EXAMPLES: [Example; 3] = [
    Example {
        tools: &["search", "read_file"],
        code: r#"import asyncio

found = await tools.search(pattern="TODO")
if found["truncated"]:
    print("incomplete:", found["reason"])
print(found["text"])
paths = ["a.txt", "b.txt"]
files = await asyncio.gather(*[tools.read_file(path=p) for p in paths])
for path, file in zip(paths, files):
    print(path, len(file["text"]))
"#,
    },
    Example {
        tools: &["read_file", "edit"],
        code: r#"before = await tools.read_file(path="a.txt")
if "old" in before["text"]:
    await tools.edit(path="a.txt", old="old", new="new")
"#,
    },
    Example {
        tools: &["run_command"],
        code: r#"check = await tools.run_command(command="make test")
if check["exitCode"] != 0:
    print(check["output"][-2000:])
"#,
    },
];

/// One example script.
pub(crate) struct Example {
    pub(crate) tools: &'static [&'static str],
    pub(crate) code: &'static str,
}

/// Renders the system prompt text for `catalog`; equal catalogs give equal bytes.
pub(crate) fn fragment(catalog: &ScriptCatalog) -> String {
    let mut text = format!("{RULES}\nThe API:\n\n```python\n{}```\n", catalog.stubs());
    for tool in catalog.omitted() {
        text.push_str(&format!(
            "\nNot callable: `{}`, because {}.\n",
            tool.name().escape_debug(),
            tool.reason()
        ));
    }
    for example in EXAMPLES
        .iter()
        .filter(|example| example.tools.iter().all(|tool| catalog.contains(tool)))
    {
        text.push_str(&format!("\nExample:\n\n```python\n{}```\n", example.code));
    }
    text
}
