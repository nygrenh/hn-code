//! The text that teaches a model to write scripts.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use crate::catalog::ScriptCatalog;

/// The provider description of `run_script`.
pub(crate) const DESCRIPTION: &str = "Run Python source using the supplied API. Call tools with await and keyword arguments. Only printed output and the last expression come back; filter and summarize data inside the script. Calls are real and effects are retained on failure. Each script starts fresh. Supply code in the code string, without Markdown fences, at most 1 MiB; write a larger file in parts. Also send a short_description: a brief action phrase naming what the script does, shown to the user in place of the code; follow its format.";

/// The provider input schema of `run_script`.
pub(crate) const INPUT_SCHEMA: &str = r##"{"type":"object","properties":{"code":{"type":"string","description":"Python source. An optional first line `# options: {\"timeout_ms\": n, \"max_output_bytes\": n}` bounds computing time (at most 120000) and kept output."},"short_description":{"type":"string","description":"A short label for the script, shown as 'Ran script <label>'. Format: a direct action phrase. Start with a verb or name the concrete target (a file, pattern, command or tool). Never open with 'This script', 'The script', 'I', 'Here' or 'Now'. Name the real subject, not 'the code' or 'the files'. A few words, no filler, no trailing punctuation, one line, at most 200 bytes. Examples: 'read the config files', 'find TODOs in src', 'run the test suite', 'rename old_name to new_name in calc.py'."}},"required":["code"],"additionalProperties":false}"##;

/// The rules, before the declarations.
const RULES: &str = r#"## Scripts

run_script runs Python with these rules:
- Send `short_description` with every script: a terse action phrase that names what the script does, shown to the user in place of the code. Start with a verb or the concrete target (a file, pattern, command or tool); never open with "This script", "The script", "I", "Here" or "Now", and never say "the code" or "the files". A few words, no filler, no trailing period. Good: "read the config files", "find TODOs in src", "run the test suite". Bad: "This script reads some configuration files for you."
- Every tool call is `await tools.name(key=value)`. It takes keyword arguments and returns a dict of data, declared below: use its fields and lists directly, never parse printed text.
- Await a call that changes anything right where you write it, or pass it directly to an awaited `asyncio.gather(...)`. Stored in a variable or a task it never starts.
- Combine the calls of one step in one script. Independent calls run at the same time in `await asyncio.gather(tools.a(...), tools.b(...))` or `await asyncio.gather(*[tools.a(path=p) for p in paths])`. Generator expressions do not work there. Never gather calls that touch the same path.
- Only printed text and the value of the last expression come back, and you see only about 4 KB per script, its start and end. So filter hard: every result is kept whole, and `recall("<call id>")` in a later script returns the same dict without running the call again.
- Do not guess the form of a result. If you do not know it, `print(r["call_id"], shape(r))` in one script and process `recall("<call id>")` in the next. If you know it, as for declared fields, do everything in one script.
- When a filter may drop something you need, also print how many lines did not match and a few of them.
- Recall a result instead of running a call again, but run it again when files changed since. `recent_calls()` finds ids you do not see.
- `truncated` means that something you asked for is missing, and `reason` says why. Check it before you rely on a list or text being complete.
- A failed call raises and stops the script, also inside gather. That is usually right. Only for independent reads where a missing item is acceptable, catch `RuntimeError` in an async function per call, and print what was skipped. A command that exits with an error does not raise: check `result["exit_code"]`. A denied call ends the script. Calls that ran are never undone.
- Every script starts with no variables or imports. `store(key, value)` keeps a JSON-like value for later scripts if this script succeeds; `load(key)` returns it or None.
- Never calculate in your head: do every calculation, such as counts, sums, percentages, dates and unit conversions, in a script and print the result. Check any number you worked out yourself this way before you state it or write it to a file. Use a script you run anyway, or else one that calls no tools.
- A Python subset with json, re, asyncio, math and similar modules. No network, processes, sleep, classes with inheritance from exceptions, or `return` at top level. Use tools instead.
- The source is type checked before it runs; a finding means nothing ran.
- Read project files with normal Python: `open(p)`, `Path(p).read_text()` without arguments, `Path.glob`, `os.walk`. Paths start at the project root. Do not start Python with `run_command` only to read files.
- Change project files with `Path(p).write_text(text)` or `tools.edit`. `write_text` creates missing folders. `open(p, "w")` works only in `SCRATCH`.
- `SCRATCH` is a private folder for temporary files, helper scripts and downloads. Commands reach it as `$HN_CODE_SCRATCH`. Commands that use it usually need approval.
- The mode decides what can be written: in "Do the work" project files and `SCRATCH`, in "Plan first" only `SCRATCH`, in "Answer questions" nothing.
- Listings include git-ignored files; `tools.find_files` skips them.
"#;

/// Examples, each with the tools it needs. Tests run every one of them.
pub(crate) const EXAMPLES: [Example; 3] = [
    Example {
        tools: &["search", "read_file"],
        code: r#"import asyncio

found = await tools.search(pattern="TODO")
if found["truncated"]:
    print("incomplete:", found["reason"])
for hit in found["matches"]:
    print(hit["path"], hit["line"], hit["text"].strip())
paths = [entry["path"] for entry in found["counts"]]
files = await asyncio.gather(*[tools.read_file(path=p) for p in paths])
for file in files:
    print(file["path"], file["total_lines"], "lines")
"#,
    },
    Example {
        tools: &["search", "edit", "run_command"],
        code: r#"found = await tools.search(pattern="old_name = 1", literal=True)
if found["truncated"] or found["cut_lines"]:
    raise RuntimeError(f"not every match is known: {found['reason']}")
for hit in found["matches"]:
    done = await tools.edit(path=hit["path"], old=hit["text"], new=hit["text"].replace("old_name", "new_name"))
    print(done["path"], done["added"], done["removed"])
check = await tools.run_command(command="make test")
print("exit", check["exit_code"])
if check["exit_code"] != 0:
    print(check["output"][-2000:])
"#,
    },
    Example {
        tools: &["find_files"],
        code: r#"found = await tools.find_files(pattern="*.rs", sort="size")
for file in found["files"][:10]:
    print(file["size"], file["path"])
if found["reason"] in ("walk_limit", "stopped"):
    print("larger files may be missing:", found["reason"])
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
