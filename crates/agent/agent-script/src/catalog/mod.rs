//! The typed declarations of the script API, shared by the checker and the prompt.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use agent::OutputKind;

pub(crate) use names::nearest;

mod names;
mod results;
mod schema;

/// Most description bytes one tool keeps in the declarations.
const MAX_INLINE_DOC: usize = 1024;
/// Most description bytes all tools together keep in the declarations.
const MAX_TOTAL_DOCS: usize = 8 * 1024;
/// Most bytes `describe_tool` returns.
const MAX_FULL_DOC: usize = 4 * 1024;

const HEADER: &str = "from pathlib import Path
from typing import Any, Literal, NotRequired, TypedDict

class _result(TypedDict):
    call_id: str
    truncated: bool  # something asked for is missing
    reason: str | None  # the limit that cut it; without truncated, line_limit or invalid_utf8 say that text was altered

";

/// Type names the declarations use themselves.
const RESERVED: [&str; 4] = ["_result", "_Tools", "_page", "_call"];

const HELPERS: &str = r#"
SCRATCH: Path  # a private folder for temporary files
class _page(_result):
    text: str
    next_offset: int | None  # pass as offset to read on

class _call(TypedDict):
    call_id: str
    script_id: str | None  # None for a script
    tool: str
    subject: str  # the command, path or pattern
    status: str  # "ok", "error" (also a nonzero exit), "denied", "timed out", ...
    exit_code: int | None
    size: int  # bytes kept of its result
    age_s: int | None
    changes_since: int  # edits and commands that ran after it

def recall(call_id: str, /) -> Any: ...  # the dict that call returned, whole; runs nothing. For a script: call_id, truncated, reason and its printed text
def recent_calls(*, tool: str = ..., contains: str = ..., script_id: str = ..., limit: int = ...) -> list[_call]: ...  # newest first, without this script's; contains looks in subject, tool="run_script" lists scripts
def read_output(call_id: str, /, *, offset: int = ..., limit: int = ...) -> _page: ...  # pages of a text too long for recall
def shape(value: object, /) -> str: ...  # fields, types, kinds of lines and odd ones in about 1 KB, for data of unknown form
def store(key: str, value: object, /) -> None: ...  # kept for later scripts if this script succeeds
def load(key: str, /) -> Any: ...  # None when absent
def delete(key: str, /) -> None: ...
def propose_plan(title: str, plan: str | Path, /) -> None: ...  # only in Plan first mode; plan is the text or a file in SCRATCH, at most 24576 bytes; one per script; replaces your earlier plan
def describe_tool(name: str, /) -> str: ...
"#;

/// A tool left out of the script API, and why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OmittedTool {
    name: String,
    reason: String,
}

impl OmittedTool {
    /// Returns the registry name of the tool.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns why no declaration exists.
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

/// The callable tools of one mode, as Python declarations.
#[derive(Clone, Debug)]
pub struct ScriptCatalog {
    names: Vec<String>,
    stubs: String,
    omitted: Vec<OmittedTool>,
    refused: Vec<String>,
}

impl ScriptCatalog {
    /// Declares every tool of `callables` that Python can call.
    ///
    /// The result depends only on the set, not on its order. A tool with an
    /// unusable name or schema is listed in [`Self::omitted`] and never
    /// affects another tool.
    pub fn new(callables: &CallableSet) -> Self {
        let mut tools = callables.descriptors().iter().collect::<Vec<_>>();
        tools.sort_by(|left, right| left.name().cmp(right.name()));
        let mut catalog = Self {
            names: Vec::new(),
            stubs: HEADER.to_owned(),
            omitted: Vec::new(),
            refused: callables
                .refused()
                .map(|tool| tool.name().as_str().to_owned())
                .collect(),
        };
        let mut methods = String::new();
        let mut types = BTreeSet::from(RESERVED.map(str::to_owned));
        let mut records = BTreeMap::<String, String>::new();
        let mut docs = MAX_TOTAL_DOCS;
        for tool in tools {
            match declare(tool, &mut docs) {
                Ok(declared) if declared.fits(&types, &records) => {
                    types.extend(declared.type_names);
                    for (name, text) in declared.records {
                        if let Entry::Vacant(entry) = records.entry(name) {
                            catalog.stubs.push_str(&text);
                            entry.insert(text);
                        }
                    }
                    catalog.stubs.push_str(&declared.types);
                    methods.push_str(&declared.method);
                    catalog.names.push(tool.name().as_str().to_owned());
                }
                Ok(_) => catalog.omit(tool, "its type names collide with another tool's"),
                Err(error) => catalog.omit(tool, &error.to_string()),
            }
        }
        catalog.stubs.push_str("class _Tools:\n");
        catalog.stubs.push_str(if methods.is_empty() {
            "    pass\n"
        } else {
            &methods
        });
        catalog.stubs.push_str("\ntools: _Tools\n");
        catalog.stubs.push_str(HELPERS);
        catalog
    }

    /// Returns the callable names, sorted.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Returns the declarations as a Python stub file.
    pub fn stubs(&self) -> &str {
        &self.stubs
    }

    /// Returns the tools that could not be declared.
    pub fn omitted(&self) -> &[OmittedTool] {
        &self.omitted
    }

    /// Returns the tools that exist but that the mode does not permit.
    pub fn refused(&self) -> &[String] {
        &self.refused
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.names
            .binary_search_by(|entry| entry.as_str().cmp(name))
            .is_ok()
    }

    fn omit(&mut self, tool: &ToolDescriptor, reason: &str) {
        self.omitted.push(OmittedTool {
            name: tool.name().as_str().to_owned(),
            reason: reason.to_owned(),
        });
    }
}

/// Returns the documentation `describe_tool` serves for one callable tool.
pub(crate) fn full_description(tool: &ToolDescriptor) -> String {
    clip(tool.description(), MAX_FULL_DOC, |omitted| {
        format!("\n({omitted} bytes omitted)")
    })
}

/// The key a tool's text body has in its result.
pub(crate) fn body_key(tool: &ToolDescriptor) -> &'static str {
    match tool.output() {
        OutputKind::Process => "output",
        OutputKind::Text | OutputKind::Diff => "text",
    }
}

struct Declared {
    types: String,
    type_names: BTreeSet<String>,
    /// Record types by name; tools that declare one alike share it.
    records: BTreeMap<String, String>,
    method: String,
}

impl Declared {
    /// Whether no type name already means something else.
    fn fits(&self, types: &BTreeSet<String>, records: &BTreeMap<String, String>) -> bool {
        let taken = |name: &String| types.contains(name) || records.contains_key(name);
        !self.type_names.iter().any(taken)
            && self.records.iter().all(|(name, text)| {
                !types.contains(name)
                    && !self.type_names.contains(name)
                    && records.get(name).is_none_or(|known| known == text)
            })
    }
}

fn declare(tool: &ToolDescriptor, docs: &mut usize) -> Result<Declared, Error> {
    let name = tool.name().as_str();
    if !names::is_identifier(name) {
        return Err(script_err!(
            InvalidTool,
            "its name is not a python identifier"
        ));
    }
    let input = schema::input(tool.input_schema(), &format!("_{name}"))?;
    let mut types = input.types;
    let mut records = BTreeMap::new();
    let result = match tool.signature() {
        Some(signature) => {
            let result = format!("_{name}_result");
            types.push_str(&results::declare(&result, tool, signature, &mut records)?);
            result
        }
        None => "Any".to_owned(),
    };
    let mut lines = vec![inline_description(tool, docs)];
    lines.extend(input.docs);
    if tool.signature().is_none() {
        lines.push("The result type is unknown: print it before relying on its shape.".to_owned());
    }
    let mut method = format!("    async def {name}(self");
    if !input.parameters.is_empty() {
        method.push_str(&format!(", *, {}", input.parameters.join(", ")));
    }
    method.push_str(&format!(") -> {result}:\n"));
    for line in lines.iter().flat_map(|text| text.lines()) {
        let line = line.replace(char::is_control, " ");
        method.push_str(&format!("        # {line}\n"));
    }
    method.push_str("        ...\n");
    let type_names = types
        .lines()
        .filter_map(|line| {
            line.strip_prefix("class ")?
                .split_once('(')
                .map(|(name, _)| name)
        })
        .map(str::to_owned)
        .collect();
    Ok(Declared {
        types,
        type_names,
        records,
        method,
    })
}

/// Returns the description within the per-tool and remaining shared budgets.
fn inline_description(tool: &ToolDescriptor, docs: &mut usize) -> String {
    let limit = MAX_INLINE_DOC.min(*docs);
    let text = clip(tool.description(), limit, |omitted| {
        format!(
            " ({omitted} more bytes: describe_tool(\"{}\"))",
            tool.name().as_str()
        )
    });
    *docs = docs.saturating_sub(tool.description().len().min(limit));
    text
}

fn clip(text: &str, limit: usize, note: impl FnOnce(usize) -> String) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let kept = text
        .get(..text.floor_char_boundary(limit))
        .unwrap_or_default();
    format!("{kept}{}", note(text.len() - kept.len()))
}

/// Joins the lines of `text` so it fits one comment.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;
