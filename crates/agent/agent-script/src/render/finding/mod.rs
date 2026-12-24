//! Located findings of the checker and the VM, shown with their source line.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use crate::catalog::{ScriptCatalog, nearest};

/// Largest rendered text of all findings.
pub(super) const MAX_TEXT: usize = 2048;
const MAX_FINDINGS: usize = 8;
/// Holds the longest error of a tool, that of `edit` with its excerpt.
const MAX_MESSAGE: usize = 1200;
const MAX_LINE_CHARS: usize = 160;
const FILE: &str = "script.py:";

const MODULES: [&str; 13] = [
    "asyncio",
    "collections",
    "dataclasses",
    "datetime",
    "functools",
    "itertools",
    "json",
    "math",
    "os",
    "pathlib",
    "re",
    "sys",
    "time",
];

/// Adds source excerpts and hints to `diagnostic`, within [`MAX_TEXT`] bytes.
pub(super) fn render(diagnostic: &str, source: &str, catalog: &ScriptCatalog) -> String {
    let mut findings: Vec<String> = Vec::new();
    for line in diagnostic.lines() {
        match findings.last_mut() {
            Some(last) if !line.starts_with(FILE) => {
                last.push('\n');
                last.push_str(line);
            }
            _ => findings.push(line.to_owned()),
        }
    }
    let mut text = String::new();
    let mut hints = Vec::new();
    let mut shown = 0;
    for finding in findings.iter().take(MAX_FINDINGS) {
        let mut block = match refusal(finding, catalog.refused()) {
            Some(text) => text,
            None => clip(finding, MAX_MESSAGE),
        };
        if let Some(excerpt) = locate(finding).and_then(|at| excerpt(source, at)) {
            block.push('\n');
            block.push_str(&excerpt);
        }
        if let Some(hint) = hint(finding, catalog)
            && !hints.contains(&hint)
        {
            block.push_str(&format!("\nhint: {hint}"));
            hints.push(hint);
        }
        // Reserve room for the omission line.
        if text.len() + block.len() > MAX_TEXT - 40 && shown > 0 {
            break;
        }
        if shown > 0 {
            text.push('\n');
        }
        text.push_str(&clip(&block, MAX_TEXT - 40));
        shown += 1;
    }
    let omitted = findings.len() - shown;
    if omitted > 0 {
        text.push_str(&format!("\n{omitted} more findings omitted"));
    }
    text
}

/// Reads the 1-based line and column of `script.py:L:C: ...`.
fn locate(finding: &str) -> Option<(usize, usize)> {
    let mut parts = finding.strip_prefix(FILE)?.splitn(3, ':');
    let line = parts.next()?.parse().ok()?;
    let column = parts.next()?.parse().ok()?;
    Some((line, column))
}

/// Shows the line at `(line, column)` with a caret, and the line before it.
fn excerpt(source: &str, (line, column): (usize, usize)) -> Option<String> {
    let index = line.checked_sub(1)?;
    let current = source.lines().nth(index)?;
    let length = current.chars().count();
    let at = column.saturating_sub(1).min(length);
    // Slide the window so the caret stays visible in a long line.
    let start = (at + MAX_LINE_CHARS / 4).saturating_sub(MAX_LINE_CHARS);
    let mut text = String::new();
    let before = index
        .checked_sub(1)
        .and_then(|before| source.lines().nth(before))
        .filter(|before| !before.trim().is_empty());
    if let Some(before) = before {
        text.push_str(&format!("{index:>4} | {}\n", window(before, 0)));
    }
    text.push_str(&format!("{line:>4} | {}\n", window(current, start)));
    text.push_str(&format!("     | {}^", " ".repeat(at - start)));
    Some(text)
}

/// Returns one screen of a line, with every character one column wide.
fn window(line: &str, start: usize) -> String {
    line.chars()
        .skip(start)
        .take(MAX_LINE_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The tool a finding says does not exist.
fn missing_tool(finding: &str) -> Option<&str> {
    let (object, rest) = finding.split_once("has no attribute")?;
    (object.contains("_Tools") || object.contains("'tools'"))
        .then(|| quoted(rest).next())
        .flatten()
}

/// Replaces a finding about a tool that exists but that the mode does not permit.
fn refusal(finding: &str, refused: &[String]) -> Option<String> {
    let name = missing_tool(finding)?;
    refused.iter().any(|tool| tool == name).then(|| {
        let at = locate(finding).map_or_else(String::new, |(line, column)| {
            format!("{FILE}{line}:{column}: ")
        });
        format!("{at}tools.{name} is not permitted in this mode")
    })
}

fn hint(finding: &str, catalog: &ScriptCatalog) -> Option<String> {
    let tools = catalog.names();
    let refused = |name: &str| catalog.refused().iter().any(|tool| tool == name);
    let names = || quoted(finding).filter(|name| !name.starts_with("_Tools"));
    if let Some(asked) = missing_tool(finding) {
        if refused(asked) {
            return None;
        }
        let near = nearest(asked, tools.iter().map(String::as_str), 5);
        return Some(if near.is_empty() {
            format!("there is no tool `{asked}`; describe_tool and the tool list show real names")
        } else {
            format!("tools similar to `{asked}`: {}", near.join(", "))
        });
    }
    if finding.contains("unresolved-reference") || finding.contains("NameError") {
        let name = names().next()?;
        if MODULES.contains(&name) {
            return Some(format!("add `import {name}`; every script imports again"));
        }
        if tools.iter().any(|tool| tool == name) {
            return Some(format!("call it as `await tools.{name}(...)`"));
        }
        if refused(name) {
            return Some(format!("tools.{name} is not permitted in this mode"));
        }
        return Some(
            "each script starts fresh; only load(key) returns values of earlier scripts".to_owned(),
        );
    }
    if finding.contains("CoroutineType") || finding.contains("unused-awaitable") {
        return Some("tool calls return their result only after `await`".to_owned());
    }
    if [
        "or an awaitable is required",
        "object can't be awaited",
        "is not awaitable",
    ]
    .iter()
    .any(|text| finding.contains(text))
    {
        return Some(
            "await only tools calls and async functions; recall, load and the other helpers return their value directly and are not awaited"
                .to_owned(),
        );
    }
    if finding.contains("cannot suspend") {
        return Some(
            "use a list comprehension or a loop here, not a generator, map or a sort key"
                .to_owned(),
        );
    }
    if finding.contains("return_exceptions") {
        return Some("catch errors with try/except inside an async function per call".to_owned());
    }
    None
}

/// Yields the parts of `text` between backticks or single quotes.
fn quoted(text: &str) -> impl Iterator<Item = &str> {
    text.split(['`', '\'']).skip(1).step_by(2)
}

fn clip(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let kept = text
        .get(..text.floor_char_boundary(limit.saturating_sub(3)))
        .unwrap_or_default();
    format!("{kept}...")
}
